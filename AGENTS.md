**IMPORTANT**: before you do anything else, run the `beans prime` command and heed its output.

This repository uses `jj` for version control. Use `jj` commands, do not use `git` commands.

Commit after every finished large task. You can always squash changes into that commit if
additional work is needed.

You do not need to use `beans` to track exploratory work or exploratory discussions. Only use beans to track
actual work, either current or future. The result of an exploration may be to create a bean to track that future
work, but the exploration itself does not need to be tracked.

## What Kiseki is

A new 3D-printer firmware + host control stack in Rust, with Klipper/Kalico as
the feature baseline. A host daemon on a small Linux machine does G-code,
kinematics and planning; microcontroller devices (Embassy firmware) execute
per-motor polynomial segments, pin schedules and sensors over a
transport-abstract protocol (USB, CAN, later others). Status: hardware-free
spike done (protocol, CAN framing, simulated device, bit-exact streaming;
triggered stops with host relay, simulator only);
first hardware bring-up (SKR Mini E3 V3.0 over USB): the firmware has run
on the board (boot, USB CDC-ACM enumeration, identify, clock exchange, motion
tick cost measured with a bench image, drivers held off). Hardware session
2026-11-30 on the Ender 3 (normal image, then `ender3-hwtest.kdl`; the Ender 3 configs of these sessions are merged into `configs/printers/ender3-skr-mini-eddy.kdl` since 2026-12-03): fans
FAN0/FAN2 switched on hardware PWM (by ear), both thermistors read at room
temperature, TMC2209 setup and read-back over UART, X/Y/Z enabled and holding,
X and Y moved 5 mm each way, X/Y endstops read, X and Y homed, a 40 mm XY
square from G-code; no heater switched, E and Z never moved, nothing printed
(hwtest beans). Hardware session 2026-12-02
(then `ender3-heat-hwtest.kdl`, watchdog on): the watchdog does
not survive the reset into Katapult (test 45; since 2026-12-03 every
image has the watchdog on, ksk-6yzp; EBB36 and H723 not measured), Kiseki's Katapult client flashed the SKR, hotend
held at 200 °C and bed at 60 °C on bang-bang, the extruder direction
fixed and 100 mm of filament fed measured exact; nothing printed. Third part of that day (the Ender 3 with a BTT Eddy USB on the toolhead, then `ender3-eddy-usb-hwtest.kdl`, driven through the daemon, then named `kiseki-daemon`): Z moved (direction fixed, hwtests 191, 193), X, Y and Z moves through the daemon (197), Z homed through the host relay by the Eddy USB probe (216: 60 homings, 40 at 3 mm/s and 20 at 5 mm/s, after two fixes for 3 faults in 25, with the earlier stepped approach; the current continuous approach has not run on hardware). The firmware crate
serves several chip families behind `src/chip/` (STM32G0B1; STM32H723 for
the Octopus V1.1 H723: USB, clock sync, thermal, inputs, 8 socket motors
with STEP on 4 GPIO ports (multi-port step slots, estimated 16 steps/tick),
TMC2209 socket modules configured over each socket's own line by a software
UART (`kiseki/driver/attach`, gated; tested on the simulator and host only);
`fw/README.md`), not yet run on hardware. Precisely timed steps
(`docs/step-timing-proposal.md`; per-motor step intervals, user decision
2026-11-29): on the G0 an EXPERIMENTAL build option,
`KISEKI_STEP_OUTPUT=timed` (one entry per motor sample played by a TIM2
compare interrupt, 5 kHz tick, analyser mirror pins for bench images);
runs in the simulator and has been measured on the SKR on the bench with
drivers off (#171, #172; no motor driven); burst output is the default.
The G0 burst motion tick is 10 kHz (800 device ticks; user decision
2026-11-30 after hardware test #73 showed four motors cannot step on
every tick at 20 kHz), with the step limit from the cost model fitted to
#73 (SKR 12 steps/tick, EBB36 25); at 10 kHz the bench (#186, drivers
off) lost motion ticks with four motors reversing at 14, traced to the
burst buffer serialising a two-sample reversal tick into five bursts and
to the due rule (ksk-dphk: now at most two bursts per tick, samples due
on the tick's scheduled time, SKR limit 12; not yet re-run on hardware,
#188, #189); the H723 stays at 20 kHz. CAN firmware for
the EBB36 CAN V1.2 toolhead (FDCAN in classic mode, discovery, node
traffic; `cargo build-fw btt-ebb36-v1.2 --board`, by hand `KISEKI_BOARD=btt-ebb36-v1.2`) builds, not run on hardware. Firmware is built with `cargo build-fw` (`<printer.kdl> --device NAME`, or `<board> --board`, which builds a printer config made in memory with one device `main` and takes firmware options as `--config-node 'KDL'` (ksk-zb42; the generic option flags are gone); the direct `fw/` builds with `KISEKI_*` variables are the development path and give the same images), and the build hash an image reports folds in its firmware options, so the host refuses at connect an image built with other options than the printer config asks for (simulator and host tests; hardware test 223). `cargo build-fw ... --flash` (flash slice 1, ksk-nku4, `crates/kiseki-flash`) builds and then flashes one device with a debug probe through `probe-rs`: identity locks for the whole run, the board found by id then previous-id, refused while owned, moving, heating, holding a driver (without `--force-release`) or of unknown state (without a terminal confirmation or `--accept-unknown-state`), exactly one probe named in full on every call, the probe bound to the board checked by the chip UID read through it (`kiseki/describe` `uid_hash`; a mismatch refuses, an unchecked identity needs a confirmation), only reads before the flash (never restarting a dead host's timer), and success only when the board answers under its new id with this run's build hash; run on the simulator over ptys with a fake `probe-rs` only, NOT on hardware (tests 229, 230); Flash slice 2 (ksk-ymwh): a Katapult board on USB (the SKR) flashes by default through Kiseki's own Katapult client (`kiseki-flash` `katapult/`: frames with CRC-16/MCRF4XX, resend on NACK/busy/timeout with a bounded budget, every block read back, no separate erase; the bootloader matched only on the USB port path the board was on, a waiting Katapult only by `--port`; signals stop between blocks, exit 3 with the recovery); run on the simulator and over ptys with a simulated Katapult, and on the SKR (hwtest 45, 2026-12-02: four flashes, each back under its id with the expected build hash; the refusals and tests 231, 232 are still open). Flash slice 3 (ksk-gfgx): an RP2040 board on USB (the Eddy USB) flashes by default through the RP2040 ROM bootloader (`rp2040-rom`: the firmware's reboot request, the boot device `2e8a:0003` matched on the same USB port path, PICOBOOT over `nusb` erasing only the image's sectors, writing the same pages as its UF2 file and reading every page back, REBOOT, the come-back check; a board already in BOOTSEL only by `--usb-path`; a hand-mounted drive by `--uf2-dir`; a missing udev rule is reported with the rule); run on a simulated ROM and a fake Eddy USB, and on the Eddy USB (hwtests 233, 234, 2026-12-02: a blank board from BOOTSEL by `--usb-path` and a running board through its reboot request, 408 pages written and read back, back as `eddy`; `--uf2-dir`, test 235, not run). Flash slice 4 (ksk-z91r): a Katapult board on CAN (the EBB36) flashes by default through Katapult over CAN (Kiseki discovery under id then previous-id, the state reads with `uid_hash`, now fasthash64 of the chip id whose low 6 bytes are the chip's Katapult CAN UUID (user decision 2026-12-02, `SEMANTIC_REVISION` 1 in the schema hash), the bootloader request over the node link, Katapult's query until that UUID answers, set node id 128, GET_CANBUS_ID, slice 2's session over the node byte stream, come-back by passive discovery; never Katapult's bus-wide clear; a board already in Katapult only by `--katapult-uuid`); run on the simulator and an in-memory CAN bus only, NOT on hardware (tests 236 to 238). First host machine
slice on the simulator: printer config (KDL), bring-up from it, cartesian and
CoreXY kinematics, homing, a print-time queue with lookahead streaming
moves continuously (extruder as a motion axis), slicer G-code
(`kiseki-printer --config configs/printers/<x>.kdl --sim exec --file FILE --stats`); simulations and
tests run in deterministic virtual time (`kiseki-time`). Input shaping
(`zv`, `mzv`, `zvd` per axis) and pressure advance run on the simulator as
a host transform stage between lookahead and segment generation
(`kiseki-machine/src/shaping.rs`; no wire change;
config `input-shaper`, `pressure-advance`; G-code `SET_INPUT_SHAPER`,
`SET_PRESSURE_ADVANCE`, `M900`; `docs/host-architecture.md` "Input shaping
and pressure advance"), not on hardware, no calibration tools. Segment fit
(user decision 2026-11-30): the corner tolerance follows the merge
tolerance and dense stretches get one cubic (order-3) segment where no
quadratic fits (host only, same error bound; `docs/motion.md` "Cubic fit
of dense stretches"); on the simulator the device queues of a 1200 mm/s
CoreXY model now hold 100 ms on the dense jobs with and without shaping,
except the fast print unshaped (77 ms: the speed limiter's lag, ksk-4h5c). Host daemon
(`docs/daemon-proposal.md`, accepted 2026-11-30): slice 1 runs on the
simulator only (`kiseki-printer --config configs/printers/<x>.kdl --sim`: owns the
machine, one serialised command queue, console G-code, one print job with
pause/resume/cancel, emergency stop outside the queue (a latch: cancels
what is queued, cleared only by a recover requested after it), typed JSON API
(`kiseki-api`) on a Unix socket and a loopback WebSocket with an Origin
check, no authentication; clients `kiseki-cli` and the web
`#/control` page). Slice 2 (real devices, ksk-dbvq): without `--sim` the
daemon opens the config's devices, retries every 2 s while none answers
(`no-device`), faults on a lost link and comes back only by an explicit
`session.reconnect`; one host process owns a device at a time (ksk-67fo: an exclusive `flock` per device node, USB id, CAN interface and CAN id in `$XDG_RUNTIME_DIR/kiseki`, for root `/run/lock/kiseki`, `KISEKI_LOCK_DIR` overrides (ksk-8ezm), taken before any open; a second daemon, a one-shot or `kiseki-device` is refused before it sends a byte; simulator and pty only, hardware test 227); the estop latch survives a restart and a fault the
board held (other than `HostLost`) latches at bring-up; a panic in any
daemon thread halts the machine and exits 70; tested on the simulator and with the real binary over a pty, and on the SKR with the Eddy USB (2026-12-02, then named `kiseki-daemon`: both devices up from one config, enable, home, moves, Z homing; hwtests 197, 214, 216; the unplug, kill and systemd tests #198 to #201 not run). Slice 2b
(ksk-2j7t, simulator only, hardware tests #220, #221): `config.reload`
and SIGHUP (a changed config ends the session as a reconnect and brings
it up again; the latch survives), `machine.abort` (ends the running
console command, no latch), `queue.clear`, `log.get`. Slice 3a
(ksk-12l3 first half, simulator and real sockets only, hardware test
#225): upload (`PUT /api/files/NAME` on the TCP port, Origin rule, 256 MiB
cap, temporary name then rename), `files.delete`, both refused for the
running job's file; a job journal (`job.json` in the data directory) so a
restart mid-print reports the last job `interrupted`, never resumed; file
requests on their own thread (never in front of an estop); server
threads joined at shutdown; web Files panel. Slice 3b (ksk-12l3 second
half, simulator only, hardware test #226): console lines during a print
and while paused are handed to the job runner and run between job lines
at the planning point under an allow-list (`M104`/`M140`/`M106`/`M107`
at once, `M105`, `M114`, `M220`/`M221`, `SET_LED`; moves, homing, modal
changes and waits refused; proposal section 16). Eddy-probe calibration through
the daemon, slice 1 (ksk-ffhm, simulator only, hardware tests 239 to
242; `docs/eddy-calibration-daemon-proposal.md` section 14): typed
`eddy.*` methods (no G-code), the `eddy`
object in the state document, `kiseki-cli eddy ...`; X/Y motion
refused during a session in the machine layer; disable, reload and
reconnect end a session. Force-move (ksk-nbu7, user decision 2026-12-02,
simulator only): relative X/Y/Z moves, homed or not, with no limit,
budget or direction check, every moved axis unhomed (G-code
`FORCE_MOVE X= Y= Z=`, `machine force-move z=-5`, daemon
`machine.force_move`, `kiseki-cli force-move`); it replaces the
eddy jog, its budget, `max-descent`, `reset-jog` and the stale-jog rule,
and Z is brought to the bed with it for calibration. Live G-code offset
(ksk-d1rt, simulator only, hardware test 255; `docs/gcode-offset-proposal.md`):
`SET_GCODE_OFFSET` / `GET_GCODE_OFFSET`, one offset per daemon session
added to every move target from the next X/Y/Z move on (mesh looked up at
the shifted XY), per-command `gcode-offset { max-change }` (default 0.5 mm),
on the console allow-list during a print, API `gcode_offset.set`/`adjust`
(immediate), state field, `kiseki-cli offset`, web Z buttons. Tokens and extensions
are not built (slices 4 and 5). Host binaries slice 4 (ksk-x7kz): the device-level commands of `kiseki-cli` (`identify`, `call`, `driver`, `bench`, `bootloader`, `devices`, `home`, `sync-toggle`, `--serial`, `--can`) are now `kiseki-device` (`docs/binaries-proposal.md` section 18). Host binaries slice 5 (ksk-mtl4, simulator only, hardware test 253): `kiseki-cli [--socket SOCK] COMMAND` is the client of a running `kiseki-printer` (`--daemon` refused; status with sensors and LEDs, temps, endstops, mesh, batch `--stats`, skip-dwell, heater calibrate with live progress, probe-at; exit codes 0/1/2/3/64) and `kiseki-cli console` the interactive session (events live, Ctrl-C aborts the running line, typed `estop` sent at once, scripts from a pipe stop at the first failure; section 19). Console line editor and TUI (ksk-opou, simulator and pty only): on a terminal the console edits the line itself (history file, Tab completion, output above the prompt, `~` in local paths) and `kiseki-cli tui` is a full-screen front end of the same runner (status panel from the `state` topic, scrollback log, input line; section 25). Host binaries slice 6 (ksk-s4w3, user decision 2026-12-03 after hwtests 196 to 201): the standalone `kiseki-cli --config ...` path is removed (`--config` refused, exit 64, with a hint to `kiseki-printer`; section 24 maps every standalone capability to its replacement). Host binaries slice 1 (ksk-ifx4,
`docs/binaries-proposal.md` section 15, simulator only, hardware test 251):
`kiseki-printer --config X [--sim] check | run FILE | print FILE | exec
LINE...` runs one command through the daemon core and exits with a defined
code (0/1/2/3/64/70/130/131): no listener unless `--socket`/`--listen`, a
private temporary data directory unless `--data`, bring-up once, virtual
time as fast as possible under `--sim`, the daemon's shutdown at the end;
first signal cancels or aborts, second estops. Slice 2 (ksk-ljpg, section
16, simulator only): the API request `gcode.batch` (console lines with
lookahead across them, no job), `exec --file FILE [--stats]` (today's
`gcode FILE` with its motion statistics, through the core) and the
standalone flags as options (`--sim-start`, `--sim-bed-tilt`,
`--sim-bed-surface`, `--sim-pty`, `--sim-scale`, `--unknown`,
`--stop-at-corners`, `--merge-tolerance`, `--allow-firmware-mismatch`,
`--force-can-reset`). Slice 3 (ksk-uwtq, section 17, simulator only,
hardware test 252): the API reaches what the standalone `machine` prompt
does: `machine.endstops`, `heater.calibrate` (progress events; abort ends
it with the heater off, estop through the halt), `probe.at`, `mesh.get`,
`sensors[]` and `leds[]` in the state document, `progress` events of Z
tilt and bed mesh, G-code `SET_FAN FAN= SPEED=`. Eddy-probe calibration through the daemon
(`docs/eddy-calibration-daemon-proposal.md`): typed `eddy.*` methods and
`kiseki-cli eddy` (slice 1, ksk-ffhm) and the web page
`#/calibration` (slice 2, ksk-z7rn; simplified by ksk-nbu7 to start,
a grid of Z force-move buttons, confirm, result; steps from the state
document, one request per click, never re-sent), simulator only, hardware tests 239 to
244. Host liveness (ksk-ah7s,
simulator only, hardware test #228): reads never restart a device's
host-loss timer (a table next to the endpoint keys in `kiseki-proto`);
a session keeps its devices alive with `kiseki/host/alive`.
Printer diagnostics (ksk-5mvm, simulator only): clock figures, driver release, heater control and °C per ADC code, forced fans, motor-frame position, bed-mesh correction, microsteps, link counters and the simulated toolhead are kept by the daemon in the state document's `diagnostics` (never a state push by themselves; `kiseki-cli status|temps --verbose`), and the heater hold summary is in `gcode.batch` statistics and a job's end (`docs/daemon-proposal.md` section 17). Extensions and the object
model are design only. Heaters,
fans, thermistors and device-side thermal safety are implemented and tested
on the simulator (`docs/thermal.md`), not yet on hardware; thermal control
runs in every machine state and heated prints run end to end on `--sim`
(print-time M104/M106, cold-extrusion guard); fans whose board-file pin
has a free timer channel run on hardware PWM (`pwm=`, not run on hardware). Printer peripherals
(user request 2026-11-30, simulator only): fans tied to the motors' enable
state (`fan { with-motors }`), temperature sensors without a heater
(`temperature-sensor`) and fans that keep one below a target
(`fan { cool }`, proportional band, never a fault for not cooling); host
rules, `docs/thermal.md` "Bound fans"; single-colour LEDs on a board fan
output (`led`, G-code `SET_LED`, `docs/thermal.md` "LEDs"). Addressable
LEDs (WS2812B/SK6812, `neopixel`, `SET_LED ... RED= GREEN= BLUE=`,
`docs/thermal.md` "Addressable LEDs"): chunked frames latched atomically,
G0 timer + DMA driver (SKR on by default, EBB36 build option, bench
chain `KISEKI_TEST_NEOPIXEL`), run on the simulator, not on hardware; no
H723 driver (ksk-zp13). Eddy-current Z probe (LDC1612 over I2C,
`docs/eddy-probe.md`): wire types, the fw-core probe trigger, a
simulated chip, the `eddy-probe` config, calibration (`eddy-probe-calibrate`,
Z brought to the bed by `force-move`) and Z homing by probe are implemented and run end to end
on the simulator (the Ender 3 example homes Z by probe); the STM32 driver
is built, not run on hardware; probe homing moves down in one
continuous triggered move until the reading enters the calibrated range,
then in checked 1 mm steps, refuses an implausible start reading and with
Z unhomed may run the whole Z travel (user decision 2026-12-02: homes
from any height; a probe that never sees the bed is not stopped by
distance; ksk-k3gr, "Approach bounds", simulator only); the EXP1 bare-coil first-run config is gone (2026-12-03; the
printer's config is `configs/printers/ender3-skr-mini-eddy.kdl` with the Eddy USB); the probe bus clock (400 or 100 kHz)
and the MCU's internal pull-ups are settings of the bus, applied by the
device at run time (ksk-i5di, user decision 2026-12-02; `i2c-bus { speed-khz;
internal-pull-ups }` in the board file or the printer config, the probe
naming it by `bus=`; power-on 400 kHz, pull-ups off; in no image or build
hash; simulator and host tests only, hardware test 246); no temperature
compensation (user decision 2026-12-01). RP2040 (`fw/kiseki-fw-rp`, ksk-aqh1 stage 1):
firmware for the BTT Eddy USB as a probe-only second device (fw-core with
no motors, 1 MHz device tick, USB CDC-ACM, LDC1612 on I2C0 at 100 kHz
with internal pull-ups by default, the coil thermistor on ADC0, reboot into
the ROM's USB bootloader by `kiseki-device bootloader`; UF2 by the in-repo `kiseki-uf2`) builds and has run on the Eddy USB (2026-12-02: USB, LDC1612 ids and readings at 100 and 400 kHz with the board's external pull-ups, hwtests 213, 217; flashed, hwtests 233, 234; the coil thermistor reads about 11 °C high, cause open); the board file declares the
probe as a board object (`eddy-probe "LDC" bus="LDC"`, 400 kHz with the
external pull-ups from test 217; a printer config names it with
`eddy-probe ... from="eddy:LDC"`, child by child overridable, and
`cargo build-fw btt-eddy-usb --board` compiles it in; ksk-m73k, host and
simulator only, hardware test 245); on the simulator Z homes through the host relay by a probe on a motorless RP2040 device (`docs/rp2040.md`), and on the Ender 3 with the Eddy USB (hwtests 214, 216). Z tilt levelling (three or more Z motors, switch probe, `z-tilt`,
G-code `Z_TILT_ADJUST`) runs on the simulator (`docs/host-architecture.md`
"Z tilt"). Bed mesh (`probing` and `bed-mesh` in the config, switch probe
by probe-at-point, eddy probe by static readings; bilinear Z compensation
with bounded subdivision and fade in the machine layer; G-code
`BED_MESH_CALIBRATE`/`G29`, `BED_MESH_CLEAR`) runs on the simulator
(`docs/host-architecture.md` "Bed mesh"); no rapid eddy scan yet. Print jobs run on the
simulator with progress, pause/resume/cancel and defined end states
(`kiseki-printer --config configs/printers/<x>.kdl --sim run FILE`, `kiseki_gcode::job`).
Live print statistics: a host telemetry tap (`kiseki-printer ... --telemetry`,
20 Hz JSON snapshots on a local socket, nothing sampled without a client)
and the separate `kiseki-monitor` (terminal UI, record/replay, WebSocket
feed; `docs/monitor.md`) run on the simulator (`--pace N` holds a
simulation to N x real time); the web UI (`web/`, Svelte + TypeScript,
uPlot charts; `kiseki-monitor --web`) shows them live with zoom into history.
Precisely timed steps (`docs/step-timing-proposal.md`, accepted; interval
mechanism, `fw-support::step_interval`) run in the simulator's timed back
end at 5 kHz (`SimStepOutput::Timed`); the default firmware emits
per-tick bursts, timed output is the experimental build option above.

## Repo map

| path | contents |
|---|---|
| `crates/kiseki-proto` | no_std wire types = the schema; endpoints/topics, `SCHEMA_HASH`, codec; `kiseki-schema-dump` bin |
| `crates/kiseki-motion-eval` | no_std canonical integer segment evaluator shared by host and device |
| `crates/kiseki-link` | `Link` trait, CAN framing codec, stream framing codec (COBS + CRC, for USB CDC-ACM/UART), in-memory links (real time `mem`, virtual time `vlink`), SocketCAN I/O, serial/pty `SerialLink` |
| `crates/kiseki-fw-core` | no_std, no alloc, HAL-independent device logic as three cores (`MotionCore`, `HouseCore`, `LinkCore`) joined by `shared` (single-writer atomics, stop words, seqlock cells, SPSC rings from `fw-support::spsc`); `Device` wraps them under one lock (step 2 of `docs/firmware-contexts-proposal.md`; tests only); `ctx::split` gives `MotionCtx` (motion interrupt) and `LinkCtx` (thread mode), which the firmware and the simulator run (step 3); feature `schedule`: the cores one at a time in any order (`Device::run_m`/`run_h`/`run_l_*`, core-level adversarial tests in `tests_schedule.rs`); adversarial schedules on `MotionCtx`/`LinkCtx` with the interrupt run inside L's operations at its preemption points (`preempt.rs`, tests only) in `tests_ctx_schedule.rs`; TMC UART datagram codec (`tmc_uart`) |
| `crates/kiseki-time` | `Clock` (real or virtual), `Monitor`, `Lock`, `World`: the deterministic virtual-time scheduler every host timer, sleep and wait goes through |
| `crates/kiseki-sim` | fw-core with a drifting simulated clock, on a thread (real time) or as virtual-time events; `SimConfig::schedule`: the firmware's order (default) or `SimSchedule::Interleaved` (cores one at a time, seeded, H and L late); simulated TMC2209 register files (fault injection); `SimConfig::step_output`: burst (default) or timed steps (`timed.rs`: fw-support's `step_interval` filler and handler on a simulated counter, a tick per step); `kiseki-sim` bin |
| `crates/kiseki-host` | host client, clock model, credit streamer, bit-exact mirror, dynamic JSON calls, TMC2209 configuration (`tmc2209`) |
| `crates/kiseki-kdl` | shared strict-KDL machinery (diagnostics, did-you-mean, include/replace/remove layering) for board files and printer configs |
| `crates/kiseki-config` | printer config loader (format 1: devices, steppers, endstops, kinematics, axes, homing, heaters, fans, extruder with pressure advance, axis input shapers, probe, probing, z-tilt, bed-mesh), validated against board files |
| `crates/kiseki-thermal` | thermal maths: sensor curves (datasheet tables, beta, Steinhart-Hart, PT1000) and ADC dividers, controllers (bang-bang, model-based), model fit, runaway monitor, simulated plant |
| `crates/kiseki-machine` | machine layer: bring-up from a config, supervision/faults, clock service, kinematics, single-move planner, print-time queue (`queue.rs`), lookahead (`lookahead.rs`), input shaping and pressure advance (`shaping.rs`), segment generation (`trajectory.rs`), homing, Z tilt (`ztilt.rs`), bed mesh (`mesh.rs`); `sim` feature: simulated printer from a config |
| `crates/kiseki-gcode` | thin G-code layer (motion and extrusion, heaters and fans, unknown-command policy) over `kiseki-machine`; print job runner (`job`: state machine, progress, pause/resume/cancel); `examples/gen_test_print` |
| `crates/kiseki-board` | loads board definition files (`configs/boards/*.board.kdl`): KDL parse, `based-on`, validation, board hash; `build_options` (the `KISEKI_*` firmware build options as one value, or an options file named by `KISEKI_BUILD_OPTIONS`) and `build_target` (chip -> crate/target/feature/profile table); used by host and firmware build |
| `crates/kiseki-uf2` | `kiseki-uf2 IN.elf OUT.uf2`: UF2 file of a firmware ELF for the RP2040 ROM bootloader (no dependencies), with a structure check; also a library (`rp2040_uf2`; `flash_pages`/`rp2040_pages`: the pages both the UF2 file and the PICOBOOT flash write, every touched sector but the last completed for erratum RP2040-E14) |
| `crates/kiseki-flash` | the firmware flash step as a library (no CLI; slice 2 adds `katapult/` (protocol, client, simulated Katapult), `katflow.rs`, `image.rs`): `plan` (method from the board's bootloader and link, `--flash-method`; finding by id, previous-id or port; `describe` for `--print`), `flash` over an `Env` trait (`SystemEnv`: by-id, sysfs USB path, `SerialLink` + `Client`, subprocesses, terminal): identity locks, Identify and state reads (reads only), refusals, `probe-rs list`, the UID identity check (`probe-rs read`), `download --verify`/`reset` naming the chosen probe in full, come-back and build-hash check; slice 1 = probe-rs, slice 2 = Katapult over USB, slice 4 = Katapult over CAN (`canflow.rs`, `katapult/can.rs`: admin ids, query and set-id, the node byte stream; `katapult/cansim.rs`: a simulated Katapult CAN node), slice 3 = RP2040 ROM (`picoboot/`: command encoding, client over the `PicobootUsb` trait, simulated ROM, the nusb backend; `rpflow.rs`); `docs/firmware-flash-proposal.md` sections 11 to 14 |
| `crates/kiseki-fwbuild` | `cargo build-fw` (root `.cargo/config.toml` alias; `build-firmware` too): resolves a board's build options into an options file (`KISEKI_BUILD_OPTIONS`), picks crate, target, chip feature and profile from `kiseki-board`'s chip table and runs cargo inside `fw/`; RP2040 also gets a UF2; `--print` builds nothing; board mode (an in-memory config from the board and `--config-node` values, ksk-zb42; the generic firmware flags are refused with their node) and printer-config mode (slice 3: `<printer.kdl> --device <name>`, options derived from the config's device incl. the `firmware { }` node and the `link id=` baked as the device id, reading only the firmware-relevant part of the config; the host warns about a `previous-id=` device), images byte-identical to the direct `fw/` commands (measured; slice 4: the derivation lives in `kiseki-config` `firmware_options` and the host expects the same hash, `BuildOptions::build_hash`); `fw/README.md` "The build tool" |
| `crates/kiseki-device` | `kiseki-device`: the device-level debug tool (identify, `call`, `driver`, `bench`, `bootloader`, `devices`, `home`, `sync-toggle`, `board check`; a simulated device in-process by default, `--serial`, `--can`; slice 4 of `docs/binaries-proposal.md`, moved out of `kiseki-cli`) |
| `crates/kiseki-cli` | `kiseki-cli [--socket SOCK] COMMAND`: the client of a running `kiseki-printer` (`client.rs`: status, gcode, batch, home, files, print, estop, abort, skip-dwell, heater calibrate, probe-at, eddy, ...; `console.rs`: the console's runner and `Front` trait; `editor.rs`: the line editor state machine, history, completion; `term.rs`: the raw-mode line front end; `tui.rs`: `kiseki-cli tui` on ratatui); `--config` refused since slice 6 (the standalone path is gone) |
| `crates/kiseki-telemetry` | telemetry tap stream format (newline-delimited JSON `hello`/`snap`/`event`), shared by the host tap (`kiseki-machine/src/telemetry.rs`) and the monitor; not the public API |
| `crates/kiseki-monitor` | `kiseki-monitor`: separate live-statistics tool (TUI, record/replay, WebSocket + static files for the web UI); sample stream in `testdata/` |
| `crates/kiseki-httpd` | small synchronous HTTP front shared by `kiseki-monitor --web` and the daemon: accept loop, request head, replies, static files, WebSocket upgrade with an `Origin` check hook (real time, no async runtime) |
| `crates/kiseki-api` | wire types of the daemon API (no I/O; `text`: plain-text renderings such as the job line): JSON envelope, the methods with their class (queued, immediate, read; `eddy.*` calibration), results, closed error codes, topics, the typed state document, `API_VERSION` 0; `tests/fixture.rs` writes `web/src/lib/api/fixture.json` |
| `crates/kiseki-printer` | host daemon, slices 1 to 3b and eddy calibration slice 1 (`eddy.rs`) (simulator; real devices through `real_source`, not run on hardware): `core` (command, intake, files, publisher threads on `kiseki-time`; `Daemon`, `DaemonHandle`, in-process `LocalClient`), `server` (Unix socket JSON lines, WebSocket `/api/ws` with the Origin check, uploads `PUT /api/files/NAME`, static files; the one real-time module), `files` (flat G-code directory: list, store, delete), `journal` (`job.json`), `oneshot` (the one-shot `run`/`exec`/`exec --file` loops, exit codes, `Signals`; binaries slices 1 and 2), `convert` (API values of machine data; slice 3's methods), `kiseki-printer` bin (`--sim` or the config's devices; daemon by default, one-shot `check`/`run`/`print`/`exec`/`exec --file`); systemd example in `docs/user/examples/` |
| `configs/printers/` | printer configs for real hardware (they also run under `--sim`; boards named by bare id and found through `../boards`; search order `--board-dir`, the config's directory, `boards/`, `../boards/`) and the test G-code files |
| `configs/sim/` | simulator-only board files (`simulated #true`) and the example printers that need one (CoreXY 4Z, Sovol Zero), flat; a printer here finds sim boards beside it and real ones through `../boards` |
| `web/` | web front end (Svelte 5 + TypeScript + Vite, uPlot): app shell with the live monitor page (`#/monitor`, fed by `kiseki-monitor --web`), the control page (`#/control`, fed by `kiseki-printer`) and the calibration page (`#/calibration`, eddy probe first, `src/lib/calibration/`), typed telemetry and API models checked against the Rust types; later the config front end; `web/README.md` |
| `fw/kiseki-fw-rp` | RP2040 firmware (in the `fw/` workspace, `cargo build-rp`): stage 1, a probe-only device (BTT Eddy USB: fw-core with no motors, USB CDC-ACM, LDC1612 on I2C0); `docs/rp2040.md` |
| `fw/` | separate Cargo workspace (not in the root workspace) for device firmware: Embassy, `fw/kiseki-fw-stm32` for every STM32 family (chip code in `src/chip/<family>.rs`: G0B1, H723; one build command per family; `src/step_events.rs`: the G0's timed step output); boards differ only by data from the board file, read via `kiseki-board` in `build.rs`; `fw/kiseki-fw-support` host-testable pieces (`step_interval`: timed step entries, queues and the event handler; `ldc1612_task`: the LDC1612 driver task shared by the STM32 and RP2040 crates, over `embedded_hal_async::i2c::I2c`); `fw/README.md` |
| `configs/boards/` | real board definition files `<id>.board.kdl` (the only boards firmware builds use) |
| `docs/` | agent-facing source of truth for design and decisions |
| `.beans/` | work tracking (beans); completed beans carry change summaries |

## Docs index

| doc | answers |
|---|---|
| `docs/overview.md` | goals, motivation, host/firmware split, timing domains, glossary |
| `docs/decisions.md` | **every key decision with reason and status; start here** |
| `docs/protocol.md` | wire protocol as implemented: header, endpoints, schema hash, link, CAN framing, streams, credit, faults, sizes |
| `docs/motion.md` | segment format, fixed point, limits, error bounds, bit-exactness rule |
| `docs/board-definition.md` | board file format and decisions (id from file stem, links, jumpers, device instance) and how host and firmware build use it |
| `docs/host-architecture.md` | host layering, machine state machine, fault policy, clock service, moves, homing, print-time queue, input shaping and pressure advance (implemented); older daemon design text (DESIGN; `docs/daemon-proposal.md` wins where they differ) |
| `docs/config.md` | printer config: format 1 as implemented (motion); overlays, conditionals, macros (DESIGN) |
| `docs/extensions-and-api.md` | extensions and API layering (DESIGN, NOT IMPLEMENTED; the first API is `docs/daemon-proposal.md`) |
| `docs/daemon-proposal.md` | host daemon: accepted design (process and thread model, states, command classes, API, jobs, config, seams, slices; eight user decisions of 2026-11-30) and, in section 12, slice 1 as built on the simulator: threads, API surface table, differences from the proposal, the estop path measured in virtual time; in section 13, slice 2 (real devices, retry, reconnect, safety argument, measurements; not run on hardware); in section 14, slice 2b (reload, abort, queue clear, log; abort vs cancel vs estop); in section 15, slice 3a (upload, delete, job journal); in section 16, slice 3b (console lines during a print: ordering, allow-list, immediate heater and fan changes, safety argument) |
| `docs/binaries-proposal.md` | host binaries restructure (ACCEPTED 2026-12-03, ksk-jlr9; every choice user-decided, one OPEN point): `kiseki-printer` -> `kiseki-printer` (daemon by default, one-shot `run` (alias `print`)/`exec`/`check` through the same core, no listener by default), `kiseki-cli` client only with `console`, device tool `kiseki-device`; grammar, exit codes, signals, API gap table, rename blast radius, slices 0 to 6 (slice 6: the standalone path removed, section 24 its capability table), decisions |
| `docs/prior-art.md` | Prunt and printhor compared with Kiseki: approaches, licensing limits, ideas, references |
| `docs/thermal.md` | heaters, fans, thermistors: device/host split, safety argument (hazard -> mechanism -> bound), sensor sources, controllers, calibration |
| `docs/rp2040.md` | RP2040 port stage 1: crate structure, device tick (1 MHz), the probe-only device (fw-core with no motors), relayed-trigger latency chain, BTT Eddy USB board facts |
| `docs/eddy-probe.md` | eddy-current Z probe (LDC1612): device/host split, wire, chip facts with datasheet references, latency budget, calibration model, homing |
| `docs/eddy-calibration-daemon-proposal.md` | eddy-probe calibration through the daemon (ksk-ih46; user decisions 2026-12-02; slice 1 built on the simulator, section 14): `eddy.*` API, session and state table, force-move replacing the jog (section 16), Z-drop paths, web page, slices, user decisions |
| `docs/gcode-offset-proposal.md` | live G-code offset (babystepping; ACCEPTED 2026-12-03, ksk-d1rt, not built): user offset separate from G92 before the bed mesh, `SET_GCODE_OFFSET`, `gcode_offset.*` API, limits, timing, tests, slices |
| `docs/tmc2209.md` | TMC2209 support: device/host split, every datasheet fact used with page, current formula and worked examples, enable timing, VM-absent behaviour |
| `docs/motion-shaping-proposal.md` | design history of pressure advance and input shaping (implemented on the simulator; what is built is in `docs/host-architecture.md` "Input shaping and pressure advance"): options, offline numbers, how the build differs |
| `docs/step-timing-proposal.md` | accepted; G0 built as the EXPERIMENTAL `KISEKI_STEP_OUTPUT=timed` option (per-motor step intervals played by a TIM2 compare interrupt, user decision 2026-11-29, replacing the slot table; bench-measured on the SKR with drivers off; burst is the default): precisely timed steps inside each motion tick: placement maths, per-chip output (G0 event interrupt, H723 DMA playback, RP2040 PIO), tick rate, migration, open questions |
| `docs/firmware-contexts-proposal.md` | firmware split into motion, housekeeping and link contexts with lock-free queues, priorities, budgets, dual-core outline (ksk-dhie: steps 1-3 built, step 3 not measured on hardware; step 4 and dual core proposal only) |
| `docs/triggered-stops.md` | homing/probing: stop groups, trigger-tick reference, keepalive, host relay (implemented, sim only); CAN stop broadcast (design) |
| `docs/development.md` | checks, test layout, lints, workflow, hardware on hand, open beans |
| `docs/firmware-build-proposal.md` | firmware build tool (accepted 2026-12-01; all five slices built: options file and chip table behind `build.rs`, `cargo build-fw <board> --board` for a board with no printer config, `cargo build-fw <printer.kdl> --device <name>`, the options in the image's build hash, and the docs, hardware-test queue and agents switched to the tool): build options from the printer config or a board via `cargo build-fw`, inventory of every `KISEKI_*` option, seam to `build.rs`, migration slices, user decisions |
| `docs/board-mode-config-proposal.md` | `cargo build-fw <board> --board` as an in-memory printer config with `--config-node` (generic flags removed) and board-level `eddy-probe` used by `from=` (PROPOSAL, ksk-g6xe): grammar, placement, hash, migration, slices, user decisions |
| `docs/firmware-flash-proposal.md` | `cargo build-fw --flash` (ACCEPTED, ksk-qec4; slice 1, probe-rs, slice 2, Katapult over USB, slice 3, RP2040 ROM, and slice 4, Katapult over CAN, built on the simulator: sections 11 to 14): methods (probe-rs, own Katapult client USB/CAN, RP2040 PICOBOOT), finding the board by id then previous-id, safety sequence before the reset, verify by build hash, slices, user decisions |
| `docs/katapult-interface.md` | Katapult bootloader interface facts (entry request, app offset, USB ids, flashtool) and their sources |
| `docs/monitor.md` | telemetry tap and `kiseki-monitor`: stream format with every field and unit, cost and non-blocking guarantees, how to run, the web UI panels, what is not covered |
| `docs/hardware-test-queue.md` | board notes and the common setup for hardware tests, and how hwtest beans work; every test itself is a bean titled `hwtest NNN: ...` (user decision 2026-12-02) |
| `fw/README.md` | building and flashing firmware |
| `docs/dev/README.md` | developer guide to the internals, 12 chapters with diagrams: overview, repo map, protocol, motion, firmware architecture, step output and drivers, thermal, triggered stops, host, simulator and tests, build system, where things stand |
| `docs/user/README.md` | user guide, 11 pages: getting started (the programs), building firmware (`cargo build-fw`, RP2040 UF2), flashing (Katapult USB/CAN, probe-rs, RP2040 ROM, by hand), `kiseki-device`, printer config (incl. the Eddy USB as a second device), `kiseki-printer` one-shot runs, supported G-code, safety and limits, the daemon with `kiseki-cli` and the web pages, one hardware status page (the only place the guide says what has run on hardware), and a comparison with Klipper (`11-compared-with-klipper.md`: design, implementation, algorithms, quality gates; no status framing, user decision 2026-12-03; Klipper facts from general knowledge, not its source or docs) |
| `docs/tools/README.md` | static HTML site of the Markdown guides: `docs/build-html.sh` writes `docs/_site/` (Node 22; offline once built) |

## Working rules

- Clean-room: never read or port Klipper, Kalico, Marlin or grbl code. Narrow
  exception (user-granted): Katapult's docs, and minimal source, may be read for
  its external interface facts only (`docs/katapult-interface.md`); no code.
  Second exception (user-granted 2026-11-27): the user's own eddy-ng at
  `~/proj/k/ng/eddy-ng` may be read in full as a reference for how a
  working eddy probe behaves; write all code fresh for Kiseki and port
  nothing line by line from `eddy-ng/sensor_ldc1612_ng.c`,
  `probe_eddy_ng/ldc1612_ng.py` or `probe_eddy_ng/probe_eddy_ng.py`
  (other authors' copyright; read them for behaviour only, copy no
  comments or structure). The LDC1612 driver is written from TI's
  datasheet. Nothing else under `~/proj/k` may be read.
  Third exception (user-granted 2026-11-30): printer configuration files
  for those firmwares (the user's own or community ones) may be read for
  facts about a printer: pin assignments, rotation distances, currents,
  which fan or sensor is which. Do not fetch one: ask the user for the
  config file needed. Read it for facts only, copy no structure or
  comments into the repo, and never commit it. Source code, docs and web
  front ends stay off limits.
- Reference PDFs (datasheets, reference manuals, vendor catalogues) live
  outside the repo in `~/proj/kiseki-docs/`. Look there before downloading;
  save any reference PDF you download there under a descriptive name
  (`<part>_<kind>_<revision>.pdf`), and cite document, revision and page in
  the docs. Never commit them. Currently: TMC2209 datasheet Rev. 1.09,
  LDC1612/LDC1614 datasheet Rev. A, EPCOS B57560G104 NTC data sheet,
  SEMITEC NTC catalogue 129M, TMC2660 datasheet Rev. 1.07, TMC5160A
  datasheet Rev. 1.17, STM32G0x1 reference manual RM0444 Rev 6, STM32G0B1
  datasheet DS13560 Rev 6, STM32H723 reference manual RM0468 Rev 3,
  STM32H723 datasheet DS13313 Rev 5. No GPL firmware sources or configs go there.
- Licence MPL-2.0. No personal names or emails in files.
- The code is the truth. If a doc disagrees with code, fix the doc or open a bean.
  Record new decisions in `docs/decisions.md` (plus the detailed doc); mark
  undecided items OPEN, unconfirmed behaviour a user would notice PROPOSED, and
  agent implementation details `impl` (see the header of `docs/decisions.md`).
- Device crates are no_std, no alloc, no panics on any input. `unsafe` is
  allowed where it is necessary (user decision 2026-11-28), never as a
  convenience: keep each use small, give it a `SAFETY:` comment saying why it
  is needed and why it is sound, allow it on that item only (crates stay
  `deny(unsafe_code)`), and record it in `docs/decisions.md`.
- Wire or evaluator changes change `SCHEMA_HASH`; host and device evaluators
  must stay bit-exact. Do not bump `PROTOCOL_VERSION` until a test version is
  tagged (user decision); the schema hash guards mismatches meanwhile.
- Build structure and capability first; record optimisation ideas as beans.
- Host code takes time and blocking from `kiseki-time` (clippy enforces);
  end-to-end tests run in virtual time.

## Workflow

How work is done in this repo. These rules apply to every agent.

**Branches and integration**

- Every piece of work happens in its own jj workspace on its own bookmark,
  never in the main checkout:
  `jj workspace add --name <n> -r main ../kiseki-ws-<n>`, work and commit
  there, and keep the bookmark on the latest commit
  (`jj bookmark set <n> -r @-`). Never move `main` from a work branch.
- Landing is gated: the work is finished and reviewed; its chain is rebased
  onto the latest `main` with no conflicted commit left; the landing gate
  (the checks below, with the full test run and Miri; "Checks and tests")
  passes on the rebased result; only then is `main` advanced. Afterwards
  `jj workspace forget <n>` and remove the directory.
- A cross-cutting change to shared foundations (test infrastructure, a rename,
  the protocol framework, the time abstraction) lands on `main` before other
  work streams start. Parallel branches are for independent features on a
  settled base; avoid two in-flight branches that touch the same crates.
- Keep branches small: one feature per branch, landed soon.

**Checks and tests**

- Run each check once. Iterate on a single crate or test first so the one full
  run is green. No repeated-run loops and no "under load" passes as routine
  verification; use them only when chasing a specific timing bug, and say why.
- Two levels of checking (user decision 2026-12-01). An agent validating its
  own work (builder, fixer, reviewer) runs the **everyday checks**: the quick
  test run (`cargo test-quick`: every test except the slow ones listed in
  `.config/nextest.toml`), clippy, fmt, and the firmware and web blocks when
  the change touches what they build. The **landing gate** is run once, on
  the rebased result, just before `main` is advanced: the full test run
  (`cargo test-gate`, slow tests included) and both Miri lines, on top of
  the everyday checks. Miri is not part of an agent's own validation.
- The slow tests are run outside the gate only by a task that touches their
  area (`docs/development.md` "Slow tests" names the area of each): that
  task runs those tests itself, before review
  (`cargo nextest run --profile gate -E 'binary(thermal)'`). A new test that
  takes 10 s or more in the full parallel run goes on the slow list with its
  area.
- Leave no background processes behind.

**Reviews**

- Independent review before landing. One review and one fix round is the
  norm; a further delta review only for safety-critical code (anything that
  can keep a heater or motor energised).
- A fix round squashes its changes into the commits they correct
  (`jj squash --into <commit>`, or edit that commit directly); it adds no
  commits of its own. A branch lands as its feature commits, not as
  feature commits followed by "fix round" commits (user decision
  2026-12-03).
- Reviewers are read-only, try to break the claims, and write their full
  findings to a file, numbered so a builder can act on them directly. The
  message back to the coordinator is a short summary (verdict, counts, check
  results, file path).
- Nothing here has run on hardware unless its hwtest bean says so. Every
  hardware-dependent claim gets an hwtest bean ("hwtest" in the title,
  `hwtest NNN: ...` with the next free number, under the area's hwtest
  epic) referencing the implementation bean (`docs/hardware-test-queue.md`
  "How hwtest beans work").

**Coordinating agents (for whoever dispatches work)**

- Agent roles are defined in `.claude/agents/`: `implementer` (builds and
  tests its own work), `reviewer` (independent, read-only, tries to break
  it), `fixer` (acts on the review file), `integrator` (rebase, conflicts,
  checks), `scout` (read-only discovery and simulator measurements),
  `designer` (proposal and decisions list, no code), `bench` (the only one
  that touches the board). Name the model on every dispatch (`sonnet` or
  `opus`); sub-agents never run on the coordinator's model unless the user
  asks (user decision 2026-11-30).

- Give each agent a narrow brief: the two or three docs that matter and the
  code it will touch, not all of `docs/`.
- Start a fresh agent for a new round once a builder's context is large
  (about 200k tokens), handing over a short handoff note and the review file,
  instead of resuming it. Builders end each round with such a note.
- Use a cheaper model for mechanical work (rebases, ports, straightforward fix
  rounds) and the strongest model for design and for safety-critical building
  and review.
- User decisions are recorded as DECIDED in `docs/decisions.md` with the date;
  an agent's own choices that change user-visible behaviour are PROPOSED until
  the user confirms them; implementation details are `impl`.

## Checks

Tests run under `cargo-nextest` (`cargo install cargo-nextest --locked`;
configuration in `.config/nextest.toml`): test binaries in parallel, the
real-time tests one at a time, a hung test killed after 300 s.

```sh
cargo test-quick                         # everyday: nextest, every test except the slow ones
cargo test-gate                          # landing gate (and tasks in a slow test's area): every test
cargo test --workspace --doc             # doc-tests (nextest does not run them)
cargo clippy --workspace --all-targets   # also enforces: no direct clock/sleep/blocking in host code
cargo fmt --check
cargo build --release --target thumbv6m-none-eabi \
    -p kiseki-proto -p kiseki-motion-eval -p kiseki-link -p kiseki-fw-core
# the firmware build tool, resolve only (builds nothing; images are built below)
cargo build-fw configs/boards/btt-skr-mini-e3-v3.0.board.kdl --board --print >/dev/null \
  && cargo build-fw btt-ebb36-v1.2 --board --print >/dev/null \
  && cargo build-fw btt-octopus-v1.1-h723 --board --print >/dev/null \
  && cargo build-fw btt-eddy-usb --board --print >/dev/null
# the same for every device of every config in configs/printers/ (add a line
# when a config or device is added)
cargo build-fw configs/printers/ender3-skr-mini-test-fixture.kdl --device main --print >/dev/null \
  && cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device main --print >/dev/null \
  && cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main --print >/dev/null \
  && cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device eddy --print >/dev/null \
  && cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device tool --print >/dev/null
# the flash plan (dry run: touches no board, runs no probe-rs)
cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main --flash --flash-method probe-rs --print >/dev/null \
  && cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main --flash --print | grep -q 'method        katapult' \
  && cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device eddy --flash --print | grep -q 'method        rp2040-rom' \
  && cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"' --flash --print | grep -q 'method        rp2040-rom' \
  && cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device tool --flash --print | grep -q 'method        katapult over CAN'
# and one real image through the tool, the tightest (EBB36 CAN with its config id
# baked, inside the EBB36's 90 % budget), from the top directory
cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device tool
# every firmware image (each link fails above its flash size budget,
# fw/README.md "Size"; check-tick-code.sh: no wide arithmetic in the
# SKR motion tick, fw/README.md "Tick code guard"; again on the timed
# image: the step event interrupt), one clippy per chip family and profile
# (and the timed option), fw fmt,
# fw-support tests:
(cd fw && cargo fmt --check && cargo build --release && ./check-tick-code.sh \
  && KISEKI_EDDY_PROBE=EXP1.4,EXP1.5 cargo build --release \
  && KISEKI_EDDY_PROBE=EXP1.8,EXP1.6 cargo build --release \
  && KISEKI_BOARD=btt-ebb36-v1.2 cargo build-small \
  && KISEKI_BOARD=btt-ebb36-v1.2 KISEKI_LINK=usb cargo build-small \
  && KISEKI_BOARD=btt-ebb36-v1.2 KISEKI_EDDY_PROBE=I2C.3,I2C.4 cargo build-small \
  && KISEKI_BOARD=btt-octopus-v1.1-h723 cargo build-h7 \
  && KISEKI_STEP_OUTPUT=timed KISEKI_STEP_MIRROR=PB5,PB8,PB9 cargo build --release --features bench-stream \
  && KISEKI_STEP_OUTPUT=timed cargo clippy --release \
  && KISEKI_STEP_OUTPUT=timed cargo build --release && ./check-tick-code.sh \
  && cargo clippy --release \
  && KISEKI_BOARD=btt-ebb36-v1.2 cargo clippy-small \
  && KISEKI_BOARD=btt-octopus-v1.1-h723 cargo clippy-h7 \
  && cargo build-rp && (cd .. && cargo run -q -p kiseki-uf2 -- \
       fw/target/thumbv6m-none-eabi/release/kiseki-fw-rp fw/target/kiseki-eddy-usb.uf2) \
  && cargo clippy-rp \
  && cargo test -p kiseki-fw-support --features build --target x86_64-unknown-linux-gnu)
```

Undefined-behaviour check with Miri (landing gate only: run once on the
rebased result before `main` is advanced, never as part of an agent's own
validation; user decision 2026-12-01), for the host-testable modules that
contain or directly support `unsafe` code (currently the logger ring, the
SPSC rings, the motion interrupt's `IrqCell` and statistics mailbox, and
fw-core's users of them; add each new such module to the filter). Miri needs the nightly toolchain
(`rustup +nightly component add miri`); only this line uses nightly,
everything else builds on stable (user decision 2026-11-28):

Both lines run under `timeout 600` (each takes a few minutes); a timeout
is a failure to be diagnosed (a wait that cannot end in some
interleaving, or a test without an iteration cap), never retried. Every
wait loop in a threaded test has an iteration cap that fails the test
with the name of the stuck condition.

```sh
(cd fw && CARGO_TARGET_DIR=$HOME/.cache/kiseki-miri timeout 600 cargo +nightly miri test \
    -p kiseki-fw-support --features build --target x86_64-unknown-linux-gnu -- log_ring spsc irq_cell mailbox)
timeout 600 cargo +nightly miri test -p kiseki-fw-core -- ctx_ tests_schedule   # seqlock cell, rings under interleaved cores, preempted L (tests_ctx_schedule)
```

Web front end (`web/`, needs Node 22; only when `web/`, the telemetry
format or `kiseki-api` changed):

```sh
(cd web && npm ci && npm run check && npm run lint && npm test && npm run build)
```

HTML site of the guides (`docs/dev`, `docs/user`; Node 22; only to read them or after changing `docs/tools/`): `docs/build-html.sh` writes `docs/_site/` (ignored).

Details and optional SocketCAN tests: `docs/development.md`.
