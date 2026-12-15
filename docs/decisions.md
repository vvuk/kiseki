# Decisions

The decisions that still constrain future work, with the reason where it
is not obvious. Read this before changing direction, safety behaviour or
anything a user chose.

**What belongs here.** A decision goes in this file only if a later change
could break it without noticing: a user decision on direction, safety
policy or architecture, a standing rule, an `unsafe` use, or an open
question. Everything else does not: syntax, defaults, limits, API fields,
exit codes, timeouts and implementation choices live in the feature's own
doc and in the code, and the history of a piece of work lives in its bean.
Superseded decisions are deleted, not struck through.

**Marks.** "(user, date)" = decided by the user. Unmarked entries are the
design as built. Open questions are in the last section. The full log as it
stood before this file was cut down (about 1100 rows) is in the repository
history at revision `d90c92ab`.

## Scope and process

- Klipper/Kalico is the feature baseline; the work is clean-room (rules and
  the three user-granted exceptions in `AGENTS.md`). One further grant was
  given for one task only: Moonraker's own API documentation and code, and
  Klipper's `get_status()` object shapes, could be read to build
  `ks-moonraker` (user, 2026-12-13). It is **not** standing and is not in
  `AGENTS.md`'s exceptions; Fluidd and Mainsail stayed off-limits
  throughout.
- Licence MPL-2.0. Rust for firmware and host.
- Build structure and capability first; optimisation ideas go into beans.
- Nothing is released: renames and removals are done at once, with no
  compatibility aliases. `PROTOCOL_VERSION` is not bumped until a test
  version is tagged; the schema hash guards mismatches meanwhile (user).
- Job queue, print history and webcams are not core. The daemon core has a
  flat G-code file store and one job at a time (user, 2026-11-30).
- Hardware tests are beans, one per test, titled `hwtest NNN: ...`, old
  numbers kept (user, 2026-12-02). Nothing has "run on hardware" unless its
  hwtest bean says so.
- Two kinds of printer config: representative, tested configs
  (`configs/printers/`) and the owner's machines (`configs/machines/`:
  `bigfoot` the Trident, `deadender` the Ender 3), each including its
  representative config and replacing what is specific to that one machine.
  Hardware tests run with the machine configs; their calibration and other
  per-instance results go only there, never into the representative configs
  (user, 2026-12-08).
- Two levels of checking: everyday checks for an agent's own work, the
  landing gate (full tests, Miri) once on the rebased result (user,
  2026-12-01). Miri runs at the gate only when the branch touches what the
  Miri lines cover (user, 2026-12-06). Tests run under cargo-nextest. Only
  the Miri line uses the nightly toolchain (user, 2026-11-28). The check
  commands are scripts in `scripts/`, not command blocks in `AGENTS.md`;
  the firmware checks have a normal set and a full set of every variation
  run only rarely (on demand, or daily in CI); one landing gate runs at a
  time on the machine, and a second refuses to start rather than wait;
  a branch touching Miri's paths may land without Miri when the user says
  so; agents report the durations the check scripts print (user,
  2026-12-08).
- Implement or fix work ends landed on `main`: once it is finished,
  reviewed, rebased and green with no major open question, the agent runs
  the landing gate with `land` without asking first. Open hwtest issues do
  not hold up landing (user, 2026-12-15).
- Build and test cycle (user, 2026-12-09): dev and test builds carry line
  tables only; `kiseki-machine`, `kiseki-gcode` and `kiseki-printer` have
  one integration-test binary each and their tests run under nextest only, not plain `cargo test`; everyday
  checks run niced, the landing gate at normal priority; affected-only
  tests are opt-in, the default everyday run stays full, and an affected
  run whose diff is documentation only runs no tests (2026-12-09); no sharing of
  compiled artefacts across workspaces (sccache, shared or seeded
  `target/`).
- Fix rounds squash into the commits they correct (user, 2026-12-03).
- Development on a printer host that cannot build (the Trident's Raspberry
  Pi CM5): host programs are cross-built on the development machine,
  deployed with the firmware images and configs of the same tree, and run
  over ssh; nothing is built on the printer host (user, 2026-12-05).
- Safety reaction time (heaters off, motors halted on host loss, link loss
  or a fault): up to about 1 s is acceptable. Do not add complexity to
  shave these bounds. Does not apply to trigger latency or step timing
  (user, 2026-11-28).

## Architecture

- A host daemon on a small Linux machine does G-code, kinematics and
  planning; microcontroller devices execute per-motor segments, pin
  schedules and sensors. Several devices per host.
- The host owns time and converts per device; every device needs a clock
  model, there is no fallback.
- Any device fault, lost link or unanswered request faults the whole
  machine: every reachable device is halted, homing is lost, motion is
  refused until an explicit `recover`. Anything decided before sending is a
  refusal that changes nothing (2026-11-26).
- Halt only stops; clearing a fault is a separate step, so a halt cannot
  mask a fault.
- Host code takes time and blocking from `kiseki-time` (clippy enforces);
  simulations and end-to-end tests run in deterministic virtual time. Known
  limitation: host processing takes zero virtual time, so "host too slow"
  cannot occur in a virtual run.
- Steppers have free names; `kinematics` maps roles to steppers (user,
  2026-11-26).
- Temperature and probe maths are on the host: devices report raw ADC sums
  and raw sensor data and apply raw limits and thresholds the host computed.

## Motion

- Per-motor polynomial segments (order <= 3, fixed point, microsteps over
  motion ticks). Position is continuous, never sent per segment; host and
  device share one integer evaluator and must stay bit-exact. Hence a
  reliable ordered link, a sequence gap is a fault.
- Bounded per-motor device queues with credit; the host releases only
  motion planned to rest; an underrun is a fault that stops the device.
- Input shaping and pressure advance are a host transform stage between
  lookahead and segment generation, with no wire change (user, 2026-11-27).
  All channels share one delay; advance applies only to moves with X/Y/Z
  motion; homing, probing and the machine's own moves are not shaped (user,
  2026-11-30).
- Segment reduction: tolerance merging (default 0.1 microstep on USB, 0.25
  on CAN), the corner tolerance follows the merge tolerance, dense
  stretches get one cubic. When a link cannot carry the segments the
  planner slows down rather than underrun (user, 2026-11-27 and 2026-11-30).
- Kinematics is host-only: no kinematics type, trait object or wire field
  on a device; a new kinematics (delta, polar) is a host-only change. On
  the host one `Kinematics` enum of implementations behind the
  `KinematicsModel` trait; `dyn` is allowed but avoided, since a daemon
  drives one printer. Cartesian and CoreXY segment output stays
  bit-identical through the seam, pinned by golden tests
  (user, 2026-12-09).
- After a probe descent's stop (triggered or not) or a travel guard
  stop, if the kinematics gives no toolhead position for the stopped
  motors, the machine faults (heaters off, every device halted, every
  axis unhomed);
  it never stays Ready with the axes shown homed
  (user, 2026-12-09).
- Unknown G-code: only a built-in list of commands that can never affect
  motion, temperature or safety is skipped; anything else unknown stops the
  job. A skipped M109 would print cold (user, 2026-11-27).
- `SET_VELOCITY_LIMIT` applies to G-code moves only; homing, probing and
  the machine's own moves use the config's limits; overrides reset at job
  start and end (user, 2026-12-02/03).
- The live G-code offset is separate from G92 and added before bed-mesh
  compensation; only a per-command change limit, no total bound; kept
  across recover, reconnect and reload (user, 2026-12-03).
- A `G28` that fails after anything moved (any kind of failure) unhomes
  every axis and clears their G-code state, like a failed
  `STALLGUARD_TUNE`; one refused before anything moved changes nothing
  (user, 2026-12-06).
- Force-move accepts any relative X/Y/Z distance, homed or not, with no
  limit or direction check; every moved axis becomes unhomed. It replaced
  the budgeted eddy jog (user, 2026-12-02).
- Resonance measurement for input shaping is built both ways: a ringing
  tower with a ruler formula first, then an accelerometer sweep
 . The sweep may exceed the
  kinematics `max-accel` only up to a separate `resonance-test max-accel`
  in the config, which defaults to the kinematics `max-accel`. It is
  started from the daemon method, the CLI or the web page, never from
  G-code. The suggested shaper is config text the user pastes, plus an
  apply at run time; the daemon does not write the config. Accelerometer
  code is in a device's image only when the config declares an
  accelerometer on it (user, 2026-12-06).
- Shapers changed by a job last only for that job: the job records the
  shapers in force at its start and restores them when it ends, on every
  path (done, cancel, abort, fault). A shaper set outside a job is
  untouched (user, 2026-12-06).
- A job cancel (`stop_motion`) does not cut committed motion: moves stay
  committed whole, so the move under way finishes, and one more if the
  cancel lands within the commit horizon (250 ms) of its end; on long
  slow moves that is tens of seconds. Planning is not changed to cut a
  committed move for a cancel; the emergency stop halts at once (user,
  2026-12-15, K-825 won't do).
- Motor groups (`docs/proposals/motor-groups-proposal.md`, K-809): a kinematics
  role with two or more steppers is a motor group (the role line is the
  declaration); an attribute on the role opts it out. A grouped role whose
  members differ in microsteps per mm, or sit on more than one device, is
  a config error, whatever the device's step output; a role with the
  opt-out is checked as before. A joined group is one segment stream
  (segment format unchanged). The host splits and joins explicitly, only
  with every motor of the device idle; devices boot split, the host joins
  at `enable`, and devices never change grouping on their own. A join
  aligns the sub-microstep phase without a step; members with inverted
  direction are allowed. The device computes the step limit of its
  current grouping at each join or split and returns it; the planner uses
  that value (no single "split" worst case); the group description and
  both limits travel in the motor-group `get` reply, `Capabilities` gains
  no field. Only `precise-ring` carries
  groups in the first build; on every other step output a group runs
  ungrouped, as before, with no refusal. The live-track merger exists
  only in images with `motor-groups`; images without a group keep
  today's merger and limits until a measurement justifies unifying them.
  A `motor-offset` plugin stage on a motor of a grouped role is refused
  at configure, pointing to the opt-out (user, 2026-12-14). Images
  without a group compile the group code out and only answer the
  motor-group `get` (no groups) and refuse `set`; they are not
  byte-identical to the images before motor groups (the new endpoints
  and schema hash are in every image), and slice 4 compares them byte for
  byte against slice 2's (user, 2026-12-15).

## Firmware and step output

- Embassy. One crate for every STM32 family (`kiseki-fw-stm32`, chip code
  in `src/chip/`); the RP2040 has its own crate; fw-core and fw-support are
  shared (user, 2026-12-01). Boards differ only by board-file data.
- Three execution contexts: motion (top interrupt, no locks), housekeeping,
  link (thread mode), joined by single-writer atomics and SPSC rings. One
  code path for all chips, the same shape for a second core (user,
  2026-11-28).
- G0 burst motion tick 10 kHz (four motors cannot step every tick at
  20 kHz, hwtest 73); H723 20 kHz. The advertised step limit comes from the
  cost model fitted to hwtest 73: SKR 12 steps per tick (user, 2026-11-30
  and 2026-12-01).
- Precisely timed steps: `step-output` is `burst` (the default), `precise-interrupt` (per-motor step intervals played by a TIM2 compare interrupt at a 5 kHz tick; EXPERIMENTAL, G0 only), `precise-ring` (motion-tick M-way merge into a sparse SPSC event ring, played by a minimal TIM2 compare interrupt at 5 kHz; a per-motor limit with `Late` above it as the other outputs; the grouping window widens above the event budget, which with today's estimated costs acts only above the limit on the G0 (on the H7 ring it acts within the limit, from 4.67 steps per motor on the Zero's three, window up to about 7.1 us; hwtest 395): whether coarsening stays is decided from hwtests 390 and 391, K-739, K-740; STM32G0 at 5 kHz, K-736; and the STM32H7 at a 10 kHz motion tick, one BSRR word per STEP port in the shared ring (user, 2026-12-14), `docs/proposals/h7-precise-ring-proposal.md`, K-764) or `precise-dma` (timer-paced DMA playback with a hardware dead-man gate, STM32H7; the H7 default once its bench hardware tests pass) (user, 2026-11-29/30, 2026-12-11, 2026-12-14). The Sovol Zero's config (`configs/printers/sovol-zero.kdl`, and so crankyfrank) uses `precise-dma` on its main board from 2026-12-11, after the bench hardware tests 374 to 376; other H7 boards keep `burst` until the H7-wide switch (user, 2026-12-11).
- precise-dma: after a lock-out the DMA playback stays stopped until
  reset (no re-arm); an idle dead-man gate trip still re-arms silently
  (user, 2026-12-11).
- precise-dma advertised limit: decision 7 of
  the DMA step output design (user, 2026-12-11: the pulse
  rule's 25 per tick, kept while the fill's cost model fits 3/4 of the
  period) is amended by the reversal rule (user, 2026-12-12, K-702,
  K-703): a tick at the limit must also hold one reversal, so the limit
  is the least of the cost model and `floor((slots per tick - 1 -
  2 * skew) / MIN_PERIOD)`, skew = `SKEW` when a driven motor has its DIR
  on another GPIO port than its STEP, else 0 (21 or 24 on the H7's 50
  slots). Derived from the renderer's constants
  (`step_ring::reversal_limit`) and computed at build time from the
  driven motors' pins, so a normal image never advertises above it;
  bench images may still set up to 25.
- STM32H7 RAM: the stack and the motion statics (`MOTION`, `MOTION_CTX`,
  `SHARED`) live in the DTCM; everything a DMA master or the USB core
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
- Release profile opt-level 2; boards with 128 KiB flash or less build
  `release-small`. The link fails above the flash budget: 85 % on every
  board (user, 2026-11-28) except the EBB36, which is at 95 % for every
  image (user, 2026-12-06: empty flash there is of no use; this replaces
  its 85 % of 2026-12-05 and 90 % of 2026-12-01). The motion tick runs
  from SRAM by default on the G0 (`tick-in-ram`, user, 2026-11-29).
- STM32F103 (Sovol Zero toolhead): the part is an STM32F103xB (128 KiB
  flash, 20 KiB RAM; hwtest 333 read it), built as the STM32F103CB. Its
  images build like every other board of 128 KiB or less (opt-level `s`,
  logging off by default) (user, 2026-12-09; this replaces the assumed
  STM32F103xE of 2026-12-08). Its flash budget is 92 % for every image
  (user, 2026-12-11, K-639), not the 85 % of other small boards.
- Boards with 128 KiB flash or less (after the bootloader offset) build
  without defmt logging by default; a rebuild with logging on is the way to
  debug such a board with a probe (user, 2026-12-05).
- Flash budgets and the writable window are measured against the chip's
  actual flash after the bootloader offset. A bootloader's own default size
  (Katapult's `FLASH_SIZE`) is not modelled: Kiseki assumes a Katapult built
  for the whole flash (user, 2026-12-05).
- The firmware keeps the status LED; the host and the printer config cannot
  bind it (user, 2026-11-26).
- Status LED: the plain slow blink (1 s on / 1 s off) means normal
  operation; every other pattern, the fast blink included, means an
  irregular state. The N-flash patterns share their flash timing and a 1 s
  pause (user, 2026-12-06).

## Safety: motors

- Drivers start released; the device never enables on its own.
- A motor with a driver register bus is refused (enable, stream, group)
  until the host configured its driver since boot. The firmware enforces
  this, with no build option to bypass it (user, 2026-11-26).
- Stepper drivers are fixed at build time from the printer config: a
  device image carries only the drivers its config uses (board-soldered
  ones and the config's socket modules alike), and there is no run-time
  attach (`kiseki/driver/attach` goes). Motors no config stepper uses are
  inert slots in the image. Every motor whose driver is in the image's
  table is gated from boot (the rule above), sockets and soldered lines
  included; a changed module needs a new image (user, 2026-12-08;
  built on the
  simulator and in the images since slice 3, 2026-12-09, not run on
  hardware).
- Host loss is detected on the device. After the timeout (default 5 s,
  configurable, can be off) it halts and releases the motors (user,
  2026-11-27). Only commands and configuration restart the timer; reads
  never do, so a tool that only looks cannot keep a dead host's board alive
  (user, 2026-12-02).
- Halt, faults and triggered stops keep the drivers enabled (releasing
  loses position and can drop Z); the host releases them after the machine
  has sat Faulted for `faulted-release-timeout` (default 600 s)
  (2026-11-26).
- A homing approach that ends without a trigger and with a motor short of
  its planned end faults the machine (user, 2026-12-02). So does one whose
  sensor device lost its arming (halted or reset from outside) or answered
  neither its group list nor its disarm in time; this covers homing,
  probe-at-point descents and the guarded eddy travel (user, 2026-12-15).
- Driver current and chopper may be changed on an enabled motor at
  standstill (no release); driver register writes are still refused while
  the motor moves (user, 2026-12-06).
- Sensorless homing on Z is accepted like on X and Y (a SpreadCycle DIAG
  stepper, `current=`): the two config refusals are lifted, since the
  homing keeps the motors enabled (user, 2026-12-06).
- A driver change on a Z motor (sensorless homing's chopper or current)
  that fails after its first register write releases that motor and
  faults the machine, as any driver fault; a Z that drops unpowered can
  fall then (user, 2026-12-07).
- Late motion ticks during triggered moves (user, 2026-12-14, K-793): a
  device stamps a trigger with the tick of the position its motors had
  actually stepped out, not the tick the input was read; every motor
  device reports the largest step lag of the arming's motors in its
  disarm ack; the host refuses the reference of a homing or probe move
  (an error, not a fault; the reference is never corrected) when a lag
  the trigger tick cannot account for passes a small bound (two motion
  ticks). The real-time simulator runs each due motion tick at its
  scheduled time. Reporting the stream count in `Triggered` was dropped.
  `docs/triggered-stops.md` "Late motion ticks".

## Safety: heaters

- Every machine fault turns every heater off, bed included, and stops
  motion; fans keep running. While Faulted the host sends only duty 0
  (user, 2026-11-27).
- A heater command is a duty with a deadline (2 s after the report it
  answers, device cap 3 s); silence turns the heater off (user).
- No watchdog, no heating: fw-core refuses heater configuration without a
  running hardware watchdog. The watchdog is on in every image, every chip
  and bootloader; opting out is for bench work only (user, 2026-12-03).
- Heaters are software PWM only; fans use hardware PWM where the pin has a
  timer channel (user, 2026-11-30).
- `max-temp` (hard limit, device shuts down) and `max-target` (highest
  target accepted) are two settings (user, 2026-11-27).
- Cold-extrusion guard, default minimum 170 °C per extruder. A feeding move
  refused at commit time faults the machine (user, 2026-11-27).
- Aborting a heat wait ends it with every target at 0 and the machine
  Ready, no fault (user, 2026-11-27).
- "All heaters off" (`heater.off_all`) is a convenience, not a safety stop
  (the emergency stop is), and works only while the printer is idle; it
  does not look ahead in the queue. Sent while the printer is not idle it
  is refused (an error, not a fault). One queued while idle that finds the
  printer not idle when it runs faults the machine then (user,
  2026-12-07).
- A thermal fuse or hardware cut-off is required for unattended printing;
  the software does not enforce it (user).
- A fan that cools a sensor (`cool`) never faults for failing to cool
  (user, 2026-11-30).
- A fan's `max-power` is a hard limit on every path, the heater link
  included, on the host and on the device; the duty a heater-linked fan is
  held at above `on-above` is configurable (a fraction of `max-power`,
  default 1). Fan duties in the API, macros and displays are fractions of
  `max-power` (user, 2026-12-11).
- "Stuck on" with duty 0 is three host rules, any one faulting: a rise
  within a sliding window (rate), a rise to above a held target, and a
  rise to above a configurable passive ceiling. Outside warming of an idle
  heater must not fault, a short at print temperature must be reported
  (user, 2026-12-06; `thermal.md` "Stuck on").
- Built-in sensor types only with a cited source.
- A heater's safety defaults come from an explicit `kind` (`bed`,
  `hotend`, `chamber`, `other`), never from its `max-temp`. Without
  `kind` the name decides (`bed`, `hotend`, `chamber` exactly; anything
  else `other`). `hotend` takes the hotend's defaults and bounds, every
  other kind the bed's. At most one heater of kind `bed`. No
  compatibility path for configs written before. M140/M190 address the
  heater of kind `bed` whatever its name; M104/M109 find the tool heater
  by the name `hotend` only (no `extruder`), else by `min-extrude-temp`.
  A heater that is evidently a hotend (it has `min-extrude-temp`, or it
  is `extruder { heater }`'s) whose kind, inferred from its name, is not
  `hotend` is refused at load; an explicitly written `kind` is accepted
  (user, 2026-12-14, K-792; `config.md`, Heater).
- Heater actions (typed calls outside the G-code stream): one that takes
  an extruder heater's target from at or above its extrusion minimum to
  below it is refused while a job prints or any non-job command runs
  (never idle or paused); a heater raise received before a later
  `machine.abort`, `job.cancel` or `heater.off_all` is dropped, never
  applied after the stop (user, 2026-12-12;
  `docs/proposals/explicit-actions-proposal.md`).

## Protocol and links

- postcard encoding; the Rust types in `kiseki-proto` are the schema,
  identified by `SCHEMA_HASH`. Every endpoint and topic has a hand-assigned
  1-byte key (2026-11-26).
- Point-to-point per link, no routing layer. A link is reliable ordered
  datagrams: USB is standard CDC-ACM with COBS and CRC-16; CAN has its own
  fragmentation (not ISO-TP).
- Classic CAN at 1 Mbit/s only; CAN FD is later work (user, 2026-11-27).
- Treated as frozen: the message header, stream framing, CAN fragmentation,
  the discovery subset needed to find a device, and the identify request
  with the `Identity` core (`docs/protocol.md`).
- Device id: derived from the chip UID by default, or the printer config's
  `link id=` baked into the image; it is the USB serial number. A device
  found only under `previous-id=` is never used: the host says to rebuild
  and flash (user, 2026-12-01).
- Chip-suffixed device ids, for identical boards (a toolchanger's tools):
  the config names the full id with the suffix flag (`link id="<prefix>-xxxx"
  id-suffix="chip"`); one image (one build hash) per prefix; each board
  appends `xxxx`, the first 4 hex digits of its Katapult CAN UUID. Two
  boards answering one full id are refused at bring-up, with no fallback
  (user, 2026-12-05).
- CAN: a passive scan never assigns or resets; bring-up resets then
  assigns; a device whose host is alive refuses an unforced reset.
- Triggered stops (homing, probing): the reference is the position at the
  trigger tick; the stop is immediate; a keepalive is mandatory for groups
  spanning devices; stops go through the host relay, whose threads ask for
  real-time priority by default (2026-11-26). A CAN stop broadcast is
  design only.
- Faults and errors get a specific kind for each condition that can be
  told apart; a generic kind (`InternalError`) only for what cannot
  (standing rule, user, 2026-12-11).
- Clock uncertainty limit for triggered moves: 350 µs by default, a setting
  of each device (user, 2026-12-02).
- One host process owns a device at a time (exclusive `flock` taken before
  any open); one daemon per CAN interface (user, 2026-12-02).
- USB mainboard as the host's CAN interface (ksk-pg52): a gs_usb interface
  on the same composite USB device, next to the CDC-ACM interface, which
  keeps carrying the mainboard's own Kiseki stream unchanged; the host
  reaches the bridged bus through SocketCAN with the existing `link "can"
  interface=`, no new host link type. Rejected: forwarding inside the
  Kiseki protocol (may come separately later); gs_usb only with the
  mainboard as a node on its own bus. Design decisions the same day: gs_usb
  is interface 0, so a bridge image's tty is `-if01`; bridge images present
  VID:PID 1d50:606f (in the kernel's gs_usb table, no udev rule), so the
  host identifies Kiseki devices by their USB strings (manufacturer,
  serial = device id), never by VID:PID; the OS sets the bridge's bit rate
  (no build-time rate; the toolhead's built rate and the config must
  agree with it); the bridge keeps forwarding through the mainboard's own
  session end and faults (user, 2026-12-08).

## Boards, firmware build, flashing

- Board definition files (`<id>.board.kdl`, the id from the file stem)
  drive both host resource names and the firmware build. A board sold with
  several MCUs is an abstract base plus one thin variant per chip (user,
  2026-11-27). One namespace per board file and per printer config (user,
  2026-12-02).
- One KDL layering rule for printer configs (`include`) and board files
  (`based-on`), by merging, replacing whole-node replacement (user,
  2026-12-14, K-PLAN-24): a node with the identity of one below merges
  into it (properties key by key, children recursively); a child without
  a block replaces whole; keyed children by their first argument, list
  children replace as a set; `remove <type> [<key>]` at any depth;
  sequential order within a file (a `remove` after the file's own
  definition is a warning, of something not there an error); type
  annotations stay refused. The rules: `docs/config.md` "Includes".
- Every board is assumed to have Katapult installed (user, 2026-11-27).
- A board's switched, PWM-capable outputs are a generic resource:
  `pwm-output` in the board file (the old `fan` keyword is an error, no
  alias), `kiseki/pwm/*` on the wire. `fan` and `led` are printer-config
  roles placed on one; the fan's device-side heater link (`FanLink`) keeps
  its name. The build options follow: `fan-pwm "board"|"software"` is
  `hardware-pwm #true|#false` (`KISEKI_HARDWARE_PWM`, default on) and the
  bench option `test-fans` is `test-pwm-outputs`
  (`KISEKI_TEST_PWM_OUTPUTS`); the old names are refused with the new
  one, no alias (user, 2026-12-04).
- Firmware options come from KDL, not environment variables, through
  `cargo build-fw`; the primary source is one device of a printer config,
  and the image holds only what the printer uses. Board mode is an
  in-memory printer config with `--config-node`. The options are folded
  into the build hash and the host refuses an image built with others. The
  direct `fw/` builds with `KISEKI_*` variables stay as the development
  path (user, 2026-12-01 and 2026-12-02; that last sentence is superseded
  by the next bullet, 2026-12-08).
- Every firmware image is built through `cargo build-fw`; the individual
  `KISEKI_*` build variables are removed (refused naming `cargo
  build-fw`; no longer read since K-775, below) and the options file's
  variable stays as the tool-to-`build.rs` transport (now
  `KISEKI_FW_BUILD_OPTIONS`). No hidden defaults: no default board in the build scripts,
  no default chip feature, no per-chip cargo aliases; a bare `cargo build`
  in `fw/` fails naming `cargo build-fw`. Check and test images are test
  config files, `fw/test-configs/<name>.kdl` (normal set) and
  `fw/test-configs/full/<name>.kdl` (full set): a `test-build` header node
  first (`board=` or `config=`/`device=`; children `clippy` (opt-in per
  file), `tick-code`, `features`, `set`) and then ordinary config nodes;
  `cargo build-fw <file>` builds that one image and `--print` names its
  checks; the tool never loops and never runs the tick check;
  `scripts/check-fw.sh [full] [--out DIR] [NAME...]` loops, and keeps
  images only with `--out`. The fixture boards live in
  `fw/test-configs/boards/`, named by a path relative to the test config.
  A checked-in `fw/rust-analyzer.toml` names one test config. `cargo
  build-fw --run` replaces the `run-*` aliases with the flash path's safety
  posture where it applies (user, 2026-12-08).
- An SPI or I2C bus is opened by device firmware (clocked, configured,
  its pins taken) only when the printer config declares it: a top-level
  `spi-bus` / `i2c-bus` node, either a board bus by `from=` or pins. Each
  declared bus becomes its own build option, derived from the declaration
  and never inferred from what is on the bus. The devices on a bus name
  the declared bus (`bus=`); one on a bus the config does not declare is a
  config error. An eddy probe always names a declared `i2c-bus` (a board
  probe taken by `from=` too); naming pins or a board bus on the probe is
  a config error that names the `i2c-bus` to declare. `cargo build-fw`
  reads no bus details from an eddy-probe or accelerometer node. Any
  board SPI bus may be declared, and a declared bus nothing uses is still
  opened. The accelerometer task is built in only when the config has an
  `accelerometer` node on the declared bus (user, 2026-12-08).
- `configs/printers/` holds configs for real hardware, `configs/sim/`
  simulator-only boards and printers; a board is named by bare id and
  searched in a fixed order (user, 2026-12-01). The real Ender 3 has one
  config, `ender3-skr-mini-eddy.kdl` (user, 2026-12-03).
- Flashing (`cargo build-fw --flash`; user, 2026-12-01/02):
  - the method follows the board's bootloader and link (Kiseki's own
    Katapult client over USB or CAN, written from Katapult's documented
    protocol; RP2040 ROM by PICOBOOT; probe-rs);
  - an energised or moving board is refused, because a reset releases the
    drivers; before the flash the tool sends reads only;
  - a bootloader is written only if the tool watched the named board turn
    into it or the user named it; ambiguity refuses;
  - a board already waiting in Katapult and named by `--port` or
    `--katapult-uuid` prints no separate unchecked-identity notice: the
    header and `Writing image directly` precede `Continue?`, and the
    unchecked identity is named in the refusal and `--yes` lines (user,
    2026-12-13, K-733);
  - success only when the board answers under its new id with the build
    hash just built;
  - `--flash` builds first; amended (user, 2026-12-05): `--flash --elf FILE`
    flashes a prebuilt image, because the image carries its build hash
    (`IMAGE_BUILD_HASH`), checked against the config's before anything is
    touched and again at the come-back;
  - `uid_hash` is fasthash64 of the chip id, whose low 6 bytes are the
    chip's Katapult CAN UUID; Katapult's bus-wide clear is never sent;
  - USB access is through `nusb` (no C libusb);
  - the flash tool does not check heaters (user, 2026-12-10, K-515): entering
    a bootloader cuts them in firmware before the reset (`enter_bootloader`);
    probe-rs is a debug path that halts the MCU and leaves heaters armed and
    configured as they are.
- The build hash stays one `u64` on the wire (frozen identify core
  unchanged) but is split (user, 2026-12-10, K-622): the upper 32 bits a
  decoded must-match word from tables (6 reserved bits 0; 8-bit board-name
  hash seeded with the CPU code, no board table; 8-bit CPU; 4-bit variant:
  STM32 flash size, RP2040/RP2350 boot2; 4-bit bootloader offset; 2-bit
  link kind), the lower 32 bits a hash of everything else that shapes the
  image. Codes are never reused. Messages decode the word; a value not in
  the format is "built by an older firmware; reflash".
  - Tables: a flash size or bootloader offset not in its table keeps a
    shared "other" code (0 and 15), not a refusal: two such values differ
    only in the config hash. The RP2040/RP2350 variant has only the boot2
    the images use (GENERIC_03h, flash clock divider 2) as code 1 (0
    invalid); rows are added when boot2 selection is built (K-623).
  - Startup (`ks-printer`): any difference is refused ("device X must be
    reflashed", decoded); `--allow-firmware-mismatch` (plain flag) allows
    all with a warning per difference. The daemon takes the flag on its
    command line, not through the API or the config (revises the
    2026-12-01 decision that kept it to the CLI).
  - Flashing: a different config hash is a plain notice; another link kind
    is refused unless `--allow-link-change`; another CPU, variant,
    bootloader offset or board-name hash is refused unless
    `--force-firmware-change` (which allows everything). A running image
    whose hash is not in the format (every board flashed before the split)
    is refused unless `--force-firmware-change`. A prebuilt `--elf` that
    differs only in the config hash is a notice.
    `--allow-firmware-mismatch` is not a flashing flag.
- The device reports an **image id** (user, 2026-12-15, K-475): a wire
  field after the frozen identify core, 32 bits of a hash of the image's
  loadable bytes written by `ks-fw build`; it takes the whole identify
  extension budget, so a further identify extension does not fit (it goes
  in `kiseki/describe`). Shown by identify, `devices` and the daemon's
  status; the daemon's bring-up only shows it, never compares it. The
  flash's come-back check requires the written image's id, with no flag
  to skip a mismatch; a board reporting none for an image with an id is a
  failure; this run's build hash on another schema with the right image
  id is a success with a notice (supersedes K-505's "not a success" for
  images with an id).
- CLI colour goes through `anstyle` and `anstream` (user, 2026-12-14,
  K-747): the programs' styles are `anstyle` values written into the
  strings, and the output streams (`kiseki-term`) strip them per stream
  (terminal, `NO_COLOR`, `CLICOLOR`, `CLICOLOR_FORCE`); text for the API,
  daemon state, logs and `--print` is plain. This replaces the hand-rolled
  `kiseki-style` crate (K-733); both crates are already in the lock
  through clap.
- The firmware tool's command line is subcommands (user, 2026-12-14,
  K-737): `ks-fw build | flash | clippy` (and `options-file PATH`; K-775),
  plus the developer commands `plan` and `debug-run` (K-762, below), each
  taking only its own flags; they replace
  `--flash`, `--run`, `--print`, `--clippy` and `--options-file`, and the
  flash dry run is `flash --dry-run` / `debug-run --dry-run`. The old flag forms
  are removed with no compatibility and no message of their own (clap's
  unknown argument). The checkout alias is `cargo fw <subcommand>`;
  `cargo build-fw` and `cargo build-firmware` are removed (user,
  2026-12-14: the `build-firmware` alias stays removed; this reverses
  decision 1 of 2026-12-01). This
  renames the commands in the bullets above, nothing else.
- Saved builds, release package only (user, 2026-12-14, K-737): a
  packaged `ks-fw` saves every image it builds (`build`, `flash`, `debug-run`)
  as `<package>/builds/<YYYYMMDD>-<release id>/<board>-<device>-<build
  hash>.elf`, `YYYYMMDD` being the package's build date (user,
  2026-12-14: per-release directories that sort by age, so older ones
  can be removed), with a key of everything that went into the build;
  `flash` and `debug-run` without `--elf` use a saved image only when its key
  is exactly this build's (through the `--elf` identity check, no
  cargo), else build, save and flash; `--force-rebuild` always builds. A
  checkout saves nothing.
- The firmware tool's developer commands are renamed and hidden (user,
  2026-12-14, K-762): `print` is `plan` and `run` is `debug-run`; the
  help lists only `build`, `flash` and `help`, the long help ends with a
  line naming `plan`, `debug-run`, `clippy` and `options-file`. The old
  names are refused with the new name, no alias.
- `ks-fw build` without `--device` builds every device of the printer
  config, a one-device config included (user, 2026-12-14, K-761); `plan`
  and `clippy` likewise cover every device. The images go to `--out DIR`
  when given (only there), else a release package's `builds/<release>/`;
  in a checkout without `--out` it is refused after the config is read
  and before cargo runs. Simulated devices are skipped with a reason, a
  config with nothing to build is an error. `debug-run` and
  `options-file` still take one device.
- `ks-fw flash` without `--device` (user, 2026-12-14, K-735; built):
  builds every device first, then pre-checks every device, then flashes
  each in turn (CAN first), stopping at the first failure; each device
  keeps its own confirmation and every refusal. In a checkout a config
  with more than one device needs `--out` (counting the devices needs the
  config loaded first, as for `build`); the images are staged where
  `build` without `--device` puts them. `--elf` and the flags that name
  one board need `--device`. So do `--dead-board`,
  `--force-firmware-change`, `--allow-link-change` and `--flash-method`
  (user, 2026-12-14); `--yes`, `--force-release`, `--accept-unknown-state`
  and `--can-interface` apply to every device. A Ctrl-C counted during a
  pre-check fails it, and one counted at any point stops the run before
  the next write, the first included (user, 2026-12-14).
  2026-12-14, K-775): `--config FILE` (a printer config), `--board ID|FILE`
  (board mode) or `--test-config FILE` (a test config), at most one of
  them; a leftover positional is refused with the flag that fits. Without
  any of the three, the printer config comes from the default lookup shared
  with `ks-printer` and `ks-device`: `--config`, then `$KISEKI_CONFIG`,
  then `$XDG_CONFIG_HOME/kiseki/printer.kdl` (`~/.config` when unset); an
  explicit empty `--config` is an error. `--board` and `--test-config` take
  no default.
- The build tool's own environment variables carry the prefix
  `KISEKI_FW_` (`KISEKI_FW_BUILD_OPTIONS`, the tool-to-`build.rs`
  transport; user, 2026-12-14, K-775). The former per-option variables
  (`KISEKI_LINK`, `KISEKI_STEP_OUTPUT`, ...) are dropped: they are no
  longer read and no longer refused (they are ignored with no message), so
  only a set `KISEKI_FW_*` variable is an error. This supersedes the
  2026-12-08 "removed and refused" wording.
- Firmware built on another machine (user, 2026-12-14): two ways, both to be built: plain
  files, and through the daemon. No `--ssh` mode, no prebuilt images in
  release packages (for now); Windows out of scope (Linux and macOS
  desktops).
- The printer stays the only place the printer config lives; the desktop
  never needs it (user, 2026-12-14). What travels is a build request:
  exactly the inputs of the build (the saved-image key without its file
  lines).
- Command names (user, 2026-12-14): `ks-fw build-request <config> --out
  <dest>` on the printer (plans only, no cargo; every device, as `build`
  without `--device`; one zip, next entry); the desktop builds a request
  with `--out` naming where the images go; through the daemon `ks-fw build
  --printer <url>` fetches the requests from the daemon API, builds and
  uploads the images, which the daemon checks and stores in its
  package's `builds/` so a normal `ks-fw flash` uses them.
- One file each way (user, 2026-12-14): `ks-fw build-request <config>
  --out <file>` writes one zip with everything every device of the config
  needs (requests and board file texts); the desktop's `ks-fw build
  <request.zip> --out <file>` writes one zip of the images (ELF/UF2 and
  keys); `ks-fw import <images.zip>` takes it on the printer. A request
  zip is recognised by a manifest entry inside it, not by its extension;
  the daemon path uses the same two zip formats on the wire. Import does
  not read the config: `flash` decides hit or miss.
- The saved-image key holds a firmware source id instead of the `RELEASE`
  text (user, 2026-12-14): SHA-256 of `fw/`, the crates `fw/` uses and the
  root `Cargo.toml`, computed at run time. The Rust toolchain is not
  pinned and not in the key (an `info` line only).
- Uploading firmware images through the daemon needs no permission of its
  own (user, 2026-12-14): the same check as every other `/api/` path (a
  regular token, none on loopback, whatever `--disable-web-auth` allows);
  the "no scopes" decision of 2026-12-06 stands. Any token holder can
  stage an image; the protection is that of the rest of the API. The
  daemon does the work by running its package's `ks-fw` as a child.
- Zip files in the firmware tool use the `zip` crate (MIT, pure Rust),
  default features off, deflate on (user, 2026-12-14); the size it adds
  to `ks-fw` does not matter.

## Probing

- Naming: "probe" is generic; everything specific to the eddy-current probe
  is `eddy-probe` / `eddy_probe`; the chip driver is `ldc1612` (user,
  2026-12-01).
- Eddy probe scope: Z homing by threshold, calibration, static-reading bed
  mesh. No temperature compensation: not wanted (user, 2026-12-01). No tap
  detection, no rapid scan yet.
- Probe Z homing works from any height and may run the whole Z travel; a
  probe that never sees the bed, or a wrong Z direction, is not stopped by
  distance (trade-off accepted). It homes in place: `xy-position` is
  optional and Z homing never moves X/Y without it (user, 2026-12-02).
- The probe bus clock and pull-ups are run-time settings of the bus, in no
  image or build hash (user, 2026-12-02).
- One LDC1612 driver task for every firmware crate, written against
  `embedded_hal_async::i2c::I2c` (user, 2026-12-01).
- Calibration runs through typed `eddy.*` daemon methods; Z is brought to
  the bed with force-move; X/Y motion is refused during a session; disable,
  reload and reconnect end it (user, 2026-12-02).
- Z tilt corrects a bed needing more than `max-correction` at a screw in
  steps of at most `max-correction`, for both probe kinds, on by default
  (`z-tilt { coarse #false }` turns it off). The whole need is checked
  against `max-total-correction` and `max-skew` before the first step; each
  step's measured change must match its prediction or the run is undone;
  the toolhead waits over the pivots' centre while the Z motors move; Z is
  homed again before the normal rounds. A bed the pass cannot read stays a
  refusal (user, 2026-12-07).

## Host daemon and binaries

- OS threads on `kiseki-time` with synchronous sockets; no async runtime
  (user, 2026-11-30).
- Own JSON envelope over a Unix socket and a loopback WebSocket; typed
  methods (user, 2026-11-30).
- State is published as an object model: typed objects named by collection
  and config name (`heaters.bed`), per-object subscriptions with field
  deltas, one selection per connection, a schema derived from the Rust
  types and served at run time. The state document is a view of it. This
  replaces the 2026-11-30 deferral of the object model (user, 2026-12-06;
  `docs/proposals/api-object-model-proposal.md`).
- One model for remote clients, extensions and macros: macro names and
  object paths are the same wherever possible (`printer.<id>.<field>` is
  that object's field), and where the path is the same the data is the same
  (meaning, unit, type, values; only the sampling moment may differ). A
  macro name differs only where a stated reason requires it; each exception
  is listed with its reason in `docs/proposals/api-object-model-proposal.md`, and
  avoiding a rename of built names is not such a reason (user, 2026-12-06).
- The model and the macro names are shaped for more than one toolhead: a
  toolhead collection, the active toolhead and toolhead 0 both exposed, and
  an `active` flag on every toolhead, of which several may be true (user,
  2026-12-06).
- No API stability promise while `api` is 0, until a test version is
  tagged (user, 2026-12-06).
- One serialised command queue for everything that changes the machine;
  the emergency stop runs outside it. Exception: explicit actions (below).
- G-code streams and explicit actions are split by how the request
  arrives. A G-code line (console `gcode.run`, `gcode.batch`, a macro, a
  file; `M106` typed in the console included) stays in its stream in
  order: `M109` then `SET_FAN` means the fan after the wait. A typed API
  call that sets an output or a live factor (fan, heater target, G-code
  offset, speed and flow factors), and the CLI words that send it, acts
  on the machine promptly, outside every stream, whether the printer is
  idle, inside a console command or inside a job (user, 2026-12-12;
  `docs/proposals/explicit-actions-proposal.md`).
- The file is the print's plan: an action acts now, and stream targets
  already on the print-time queue (up to about 2 s ahead) still apply when
  their time comes; nothing drops them (user, 2026-12-12, K-148 declined).
- Fan and heater actions do not act during homing and probing: a homing,
  `probe.at`, Z tilt, bed mesh or eddy sweep holds the machine lock for
  the whole operation and actions wait until it ends; the lock is not
  released between axes or points (user, 2026-12-15, K-726 cancelled).
- `kiseki-cli` is as featureful as the web UI: every capability of the
  web pages has a CLI word (user, 2026-12-12).
- Nothing is re-energised or released without the user: `recover` and
  `reconnect` are explicit, and a print interrupted by a restart is
  reported, never resumed (user, 2026-11-30).
- The emergency stop is a latch: it cancels what is queued and is cleared
  only by a recover requested after it. It survives a daemon restart, and
  a fault a board held at bring-up (other than `HostLost`) latches the same
  way (user, 2026-11-30 and 2026-12-01). A panic in any daemon thread
  halts the machine and exits. One exception: a panic in the monitor
  feed (history and its clients, which share no lock with the machine) is
  contained: logged, the feed off until the daemon restarts, printing
  continues; the telemetry sampler, which takes the machine lock, still
  halts (user, 2026-12-11).
- Network: Unix socket by file mode, loopback TCP with a WebSocket `Origin`
  check, no authentication yet; a non-loopback bind only on purpose (user,
  2026-11-30).
- Remote access assumes a trusted intranet: no TLS; a non-loopback bind
  requires a token (named tokens in a file), loopback may, the Unix socket
  never does (user, 2026-12-06).
  Exception: `--disable-web-auth` (`ks-printer serve` and `ks-moonraker`,
  K-716, K-759) drops the token, the trusted-range and the Origin checks
  for a non-loopback bind; the default listen address stays loopback and
  a bare IP address in `--listen` takes the default port.
- Console lines during a print run between job lines under an allow-list
  (heater and fan changes, reads, feed and flow factors, LEDs, the G-code
  offset); moves, homing, modal changes and waits are refused (user,
  2026-12-01).
- Daemon SIGINT/SIGTERM: the job is cancelled, then shutdown with heaters
  off and motors released (user, 2026-12-01).
- Binaries (user, 2026-12-03): `ks-printer` is the daemon and, with a
  subcommand, a one-shot run through the same core that listens on nothing
  by default; `ks` is only the client of a running daemon;
  `ks-device` is the device-level tool. There is no standalone path.
- Program names (user, 2026-12-13, K-714): every program has the prefix
  `ks` (`ks-printer`, `ks`, `ks-device`, `ks-fw`, `ks-uf2`, `ks-sim`,
  `ks-schema-dump`); crate and package names keep `kiseki-`; the systemd
  unit is `kiseki.service`.
- The monitor's feed (telemetry history, `/monitor/ws`, `/monitor/history`)
  runs inside the daemon process on its own threads, on the daemon's port
  and token; there is no separate monitor binary, unit, port or proxy, and
  telemetry can be turned off. The feed stays a diagnostic stream, not the
  daemon API; the host renders nothing (user, 2026-12-11, replacing the
  separate tool of 2026-11-28 and the reverse proxy of 2026-12-06). Diagnostics
  in the state document never cause a state push by themselves (user,
  2026-12-03).
- Web front end: Svelte 5, TypeScript and Vite in one project that the
  control and configuration pages grow from (user, 2026-11-28).

## Extensions and macros

Design: `docs/proposals/extensions-proposal.md` (PROPOSED).

- Extensions are Python in a separate process (an extension host the
  daemon starts and supervises, talking over the daemon API), not
  in-process. In-process embedding may come later; the design neither
  rules it out nor depends on it (user, 2026-12-03).
- One extension host runs many extensions, and several hosts are
  possible; an extension's identity (commands, state, faults,
  cancellation) is per extension, not per connection (user, 2026-12-03).
- The programming model is an async function with a `printer` object,
  not a generator of commands (user, 2026-12-03).
- Plain macros are extended G-code in the printer config (control lines
  and `{}` expressions), evaluated line by line; scripting beyond that is CPython in the
  extension host; no embedded second scripting engine (user, 2026-12-03).
- Per-move hooks are out of scope for now; the design must not close the
  door to them (user, 2026-12-03).
- A plugin is a directory with a `plugin.kdl` manifest (commands,
  parameters, options, state schema, what it may call), checked at
  config load without running plugin code. It has two kinds of part: an
  **extension**, out of process at command time over the daemon API,
  and **motion stages**, shared libraries the daemon loads and calls at
  print time behind one small ABI per stage kind, with no host API
  (user, 2026-12-14; `docs/proposals/plugin-interface-proposal.md`).
- An extension and its stage share no memory and never call each
  other: the host carries parameters and live controls down and a trace
  back. A parameter change applies at the motor's next rest, without a
  flush, also during a print (user, 2026-12-14, for now).
- An extension host is any program speaking the envelope and the yield
  rule, not only Python; one host process per plugin (user, 2026-12-14,
  for now; this replaces "one extension host runs many extensions" as
  the default).
- Phase correction and Shake&Tune are to be rebuilt as GPL-3 Kiseki
  plugins outside this repo; the plugin interface is built to carry
  both. The daemon stays MPL-2.0 and ships no plugin code (user,
  2026-12-14).
- A plugin's process may render images and publish them as artifacts
  the daemon serves; "the host renders nothing" (2026-12-11) is about
  the printer daemon (user, 2026-12-14).

## Design intentions, not built

From `docs/config.md`; revisit when the
work starts.

- Native Rust extensions as crates in a custom host build (superseded
  2026-12-14 by plugin motion stages, above).
- The front-end API is a clean break from Moonraker. No Klipper macro or
  `printer.cfg` compatibility. Moonraker compatibility is a **separate
  program** in front of the daemon (`ks-moonraker`, K-718): the daemon's
  own API stays as it is and gains nothing Moonraker-shaped, and the shim
  is a client like any other (user, 2026-12-13).
- Config: KDL with includes; the host never rewrites user files (overlays
  with recorded base values). Macros are evaluated command by command with
  live state.

## `unsafe` register

Rule (user, 2026-11-28): `unsafe` in device crates is allowed where
necessary, never as a convenience; each use is small, has a `SAFETY:`
comment, is allowed on that item only (crates stay `deny(unsafe_code)`;
fw-core stays `forbid`), and is listed here.

| where | what | why |
|---|---|---|
| `fw/kiseki-fw-stm32/src/panic.rs` | `HardFault` and `DefaultHandler` | cortex-m-rt requires `unsafe fn`; they only force the safe levels and halt |
| `fw/kiseki-fw-stm32/src/panic.rs` | `hard_fault_vector`: the `HardFault` entry in `global_asm!` (STM32F103 images, stack below the statics, K-618; STM32H7 images, stack at the bottom of the DTCM, K-665): the stacked PC is read from the frame at SP only when SP is within the stack (`_stack_end` to `_stack_start - 32`), then on every path SP is moved to `_stack_start` before the Rust handler runs, so the handler never runs on the faulting SP. On the F103 an overflow reaches it only if its first write below the SRAM lands in the 2032 reserved bytes there (RM0008 Rev 21 p. 50; `ks-fw build` bounds the frames with `fw/check-stack-frames.sh`; hwtest 363); on the H7 the 896 KiB below the DTCM are reserved (RM0433 Rev 9 p. 131, RM0468 Rev 3 p. 133) | after a stack overflow the core enters HardFault with SP below the SRAM, and the first push of a Rust prologue at priority -1 would lock the core up (ARM DDI 0403E.b B1.5.11, B1.5.15); only assembly can run before SP is valid |
| `fw/kiseki-fw-stm32/src/logger.rs` | `_SEGGER_RTT` symbol, `Sync` impls for the RTT header and the frame-state cells, the `&mut` in `with_frame`, `impl defmt::Logger` | a global logger cannot be written without them |
| `fw/kiseki-fw-stm32/src/ramtext.rs` | the `tick-in-ram` boot copy (word copy and read-back between linker symbols, before SysTick starts) | code must be placed in RAM before it runs |
| `fw/kiseki-fw-stm32/src/chip/g0.rs`, `h7.rs`, `f1.rs`; `fw/kiseki-fw-rp/src/main.rs` | NVIC priority register stores and the SysTick priority in `set_interrupt_priorities` | no safe API sets priorities |
| `fw/kiseki-fw-stm32/src/chip/h7.rs` | `store_katapult_request`: one `STRD` (inline asm) of the Katapult request to its slot | the AXI SRAM's ECC word is 64 bits and a narrower write is lost across the reset (ST AN5342 Rev 9 p. 4, RM0468 Rev 3 p. 140, ksk-rjfh); no safe API makes a single 64-bit store on the M7 (no `AtomicU64`) |
| `fw/kiseki-fw-stm32/src/chip/h7.rs` | `store_katapult_request_dtcm` (H750 only): the Katapult request also at the DTCM's end, `0x2001_FFF8`, plus a dummy word store, by inline asm to fixed addresses | the installed Katapult may read its slot there (the stock RAM layout); the image's DTCM region ends 16 bytes below the DTCM's end (`chip::DTCM_TOP_RESERVED`, K-665), so no Rust object exists at those addresses to write through (RM0433 Rev 9 §2.4, pp. 136-137) |
| `fw/kiseki-fw-stm32/src/chip/h7.rs` | `dtcm_clear`: `__pre_init` in `global_asm!` (STM32H7 images, K-665): before cortex-m-rt initialises RAM, every word of the image's DTCM region (the stack and the motion statics `motion::MOTION`, `MOTION_CTX`, `SHARED`, all `.bss`) is written with zero by whole-word stores, using r0-r3 and no stack | the DTCM's content after power-on is undefined and its ECC is checked on every read and partial-word write (RM0433 Rev 9 pp. 137, 140; RM0468 Rev 3 pp. 140, 144), so no word may be read or partly written before a whole-word write; the statics there are outside cortex-m-rt's one `.bss` range, and only code that runs before any Rust code can give them their zero initial value soundly |
| `fw/kiseki-fw-stm32/src/can_link/bxcan.rs` | `FovrLatch::on_interrupt`: the `unsafe fn` of embassy's interrupt `Handler` trait (two register accesses and an atomic add inside) | the bxCAN's FIFO overrun flag has to be read in the receive interrupt before embassy's handler clears it; a handler bound with `bind_interrupts!` implements that trait |
| `fw/kiseki-fw-stm32/src/step_events.rs` | `NVIC::unmask(TIM2)`; the TIM2 handler's `UnsafeCell` state (`Owned`) | no safe unmask; an `IrqCell` claim would cost every handler entry (precise-interrupt step output only) |
| `fw/kiseki-fw-stm32/src/precise_ring.rs` | `NVIC::unmask(TIM2)`; the TIM2 player's `UnsafeCell` state (`Owned`, `RingPlayer`) | as `step_events.rs` (precise-ring step output only, K-736; the event ring itself is atomics, no `unsafe`). The same code on the STM32G0 and the STM32H7 (K-774); on the H7 `start` also forms the player reference once, under PRIMASK before TIM2 is unmasked, to write its first value (the static is all zero so that it can be linked in the DTCM) |
| `fw/kiseki-fw-stm32/src/can_bridge.rs` | `ccu_ccfg`: FDCAN_CCU_CCFG built from its address (0x4000_A804, RM0468 Rev 3 pp. 137, 2628; the same address on the H750, RM0433 Rev 9 pp. 135, 2581); `NVIC::unmask(FDCAN1_IT0)` | `stm32-metapac` 21 has no block for the clock calibration unit, whose bypass the CAN bridge writes once at boot (its supporting value `fdcan_bridge::ccfg_bypass` is host-tested; the register access itself is in the firmware crate, which neither the host tests nor Miri run); no safe unmask (H723 and H750 CAN bridge only) |
| `fw/kiseki-fw-support/src/spsc.rs` | slot write and read of the SPSC ring, `Sync` impl (Miri-tested) | shared ring storage needs interior mutability |
| `fw/kiseki-fw-support/src/irq_cell.rs` | `IrqCell`: value write, the `&mut` in `with`, `Sync` only with `single-core` on bare metal (Miri-tested) | the motion interrupt owns `MotionCtx` without a lock; a dual-core user needs an atomic claim instead |
| `fw/step-time-bench` | `no_mangle` / `link_section` items | QEMU bench, not shipped |

## Open

- Cross-device sync target (25 µs is a placeholder).
- Fault behaviour finer than "fault the whole machine".
- Performance targets.
- Whether extrusion should follow the shaper's smoothing of the toolhead
  speed.
- Axes that drop when the drivers release: a general answer (ksk-p09v).
  Holding some motors (Z) while releasing others on host loss (blt-vpu7).
- A driver-only reset (VM dip with the MCU up) is found only by host GSTAT
  reads (blt-svab).
- Precise-interrupt step output: about 10 % of step intervals deviate by more than 1 µs
  on hardware (hwtest 173), attributed but not proven to interrupt-masked
  sections. Whether a lag beyond the catch-up cap should raise `Late`
  (triggered moves are decided, "Safety: motors", 2026-12-14, K-793; the
  general question stays open).
- `tick-in-ram` on the H723.
- H723 facts taken from headers and HALs, not checked against a document
  or the board (hwtests 106 to 115): VDD33USB wired to 3.3 V, the AXI SRAM
  request slot surviving a reset, the maximum ADC3 clock, the HSI spread
  over temperature, the crystal value, IWDG1 across the Katapult reset,
  PINRSTF on internal resets, the board's pulls and heater/fan polarity.
- Where the host gets chip capability data (blt-epcd).
- Asymmetric link delay biases clock sync by half the asymmetry: measure on
  hardware (blt-yumy).
- Worst-case machine-lock hold in front of a halt, and the estop latency,
  on hardware (hwtest 198).
- How the monitor's stream and the control API share one port: answered
  by the decision on the monitor's feed (user, 2026-12-11, above).
- Katapult or another bootloader on the RP2040.
- A real USB VID/PID for non-bridge images; 0x1209/0x0001 is a
  private-testing placeholder (blt-pq1s). Bridge images use 1d50:606f.
- Smallest targets (STM32F042 sensor-only, STM32F072 motion): unproven
  (blt-6qce).
- PS-ON and other config-named outputs.
- The MCU's internal temperature sensor as a sensor source (ksk-cwoh).
- Heating a heater that is neither extruder nor bed from G-code.
- Saving the G-code offset to the config.
- One expression language for config conditions and macros.
- EtherCAT: a different abstraction (actuator level), intent undecided.
