# Thermal: sensors, heaters, fans, control, safety

Device logic in `kiseki-fw-core` (`thermal.rs`), host in `kiseki-thermal`,
`kiseki-config` (`thermal.rs`), `kiseki-machine` (`heater.rs`,
`peripherals.rs`) and the G-code layer; the STM32 ADC and outputs in
`fw/kiseki-fw-stm32/src/adc.rs` and `hal.rs`. Explainer:
[`docs/dev/07-thermal.md`](dev/07-thermal.md); config keys:
`docs/config.md` "Heaters and fans".

## Architecture

The split follows the motion design: knowledge on the host, enforcement
that must not depend on the host on the device.

**Device** (fw-core, HAL-independent: the simulator and the STM32 run the
same code):

* **Sampling**: every ADC channel (board `thermistor`s in order; beside an
  RTD converter only the ones the config uses, "RTD converters" below) is read
  16 times per report period from the board's latest conversion
  (`Thermal::adc_read`), every `tick_rate / 64` device ticks (15.625 ms);
  the **raw value** is the sum of the 16 conversions (12-bit ADC: 0..65 520).
  Every 250 ms (`REPORT_HZ` = 4) the device checks the limits of every
  configured heater on the sums and publishes a `ThermalReport` (raw sums,
  tick, the duty each heater applies, forced fans). Never temperatures.
* **Outputs**: software time-proportioning at the resolution of the
  thermal slot of the tick rotation (every 4th motion tick: 400 µs in a
  G0 burst image at 10 kHz, 200 µs on the H723 at 20 kHz, 800 µs in a
  5 kHz precise G0 image): heaters with the configured period (default
  100 ms: 250 steps in a G0 burst image, 500 on the H723; fine for
  MOSFET-switched DC loads; for a zero-cross SSR on mains use 1000 ms so
  one period holds 100 half-waves at 50 Hz), PWM outputs at 100 Hz (25
  steps in a G0 burst image, 50 on the H723; outputs on a timer channel
  use hardware PWM instead). The remainder is carried across periods
  (`thermal::Pwm`): each sample turns the output on while at least half
  the next interval of on-time is still owed, so the delivered duty equals
  the requested one on average, with an error bounded by about two sample
  intervals that does not grow and has no fixed sign (only the rounding of
  the per-period on-time to a whole device tick remains, under 1 tick per
  period). Without the carry, a period that is a whole number of sample
  intervals repeats the same rounding every period, a bias of up to one
  step (2 %) of one sign. A duty change mid-period owes its share of the
  rest of that period, so it acts at once (fw-core test
  `thermal::pwm_tests::average_duty_is_exact_over_many_periods`). Edges
  fall on the thermal slot's grid.
* **Idle cost**: with every heater and PWM output off and no command since
  (always the case with nothing configured), a thermal slot between two
  ADC samples does nothing but keep the PWM clock (`ThermalCore::idle`);
  the ADC samples, the level re-assertion and the report checks run as
  before, and the report is assembled only when a host is listening.
* **When it runs**: fw-core's `Device::tick` runs the fast path every
  motion tick and one housekeeping item of `CHORE_ROTATION`; thermal is
  in slots 0 and 4 of 8. Every time bound below that depends on how often
  the device checks grows by at most 4 motion ticks for thermal (deadline
  expiry, report and checks, re-assertion) and 8 for the host-loss watch
  and the supervisor-beat check: at most 1.6 ms in any image, against
  bounds of hundreds of ms or more. A fault a housekeeping item raises
  turns the heaters off in that tick and is reported on the next one.
* **Hardware PWM**: "PWM outputs: hardware timer or software" below.
* **Safety** in raw units (below).

**Host**: sensor models turn raw sums into °C and back; the machine
configures each heater's raw limits from the model at bring-up, runs the
controller once per report and sends the duty **with a deadline 2 s after
the report's device tick** (`kiseki_machine::heater::HOLD`), runs the
°C-level runaway monitor, and turns every heater off on any machine
fault.

Heater and PWM output commands are **topics** (fire and forget), not
requests. The device's answer is in the next report (applied duty), which
the host sees anyway; a request would add a reply per command and block
the control loop on link round trips inside moves and homing. Refusals are
counted (`Device::thermal_refused`).

Thermal reports are kept by the host `Client` in their own queue
(`Client::take_thermal`), separate from events, because moves and homing
drain events. The machine processes them in every service pass (the
background service when idle, every operation's own wait loops, and the
triggered-move wait through `trigger::run_with_idle`), so control never
pauses during a long homing approach (test: Z homing for 23 s while
holding 200 °C, ± 0.4 °C).

## Safety argument

Primary requirement: a heater must not run away whatever the host, the
link or the control algorithm do. The device enforces everything it can
without temperature maths; the host adds what needs temperatures and the
target. Time bounds are from the simulator tests (virtual time, exact)
with the default numbers (hotend: `max-temp` 275-285 °C, 40 W / 15 J/K
plant). Every rule's number is configurable within a range, and some
pairs within a bound between them, that keep the rule able to fire and
keep it from firing on the simulated healthy heaters and idle ones
warmed from outside (K-402: no 0 or huge value switches a host rule off; the "stuck
on" rate rule faults only faster than 10 °C/min, and the model
divergence window is bounded per °C of `stuck-rise` too; "not heating" and the device
rule demand no faster heating than the defaults and leave a lag
allowance at switch-on; `max-target` - `hold-band` at least 30 °C). The
ranges, the bounds and what they rest on are in `docs/config.md`,
"Heaters and fans", the Heater list. `kiseki-config/tests/runaway_corners.rs`
walks the heating-rate bound along its line and puts the other keys at
their strictest accepted values on simulated plants, healthy and idle;
those scenarios do not fault (what the test does and does not model is
in config.md). The sensor curve must give one temperature per resistance
over the heater's range (K-603), so a reading never stands for two
temperatures.

| hazard | mechanism | where | bound |
|---|---|---|---|
| host crashes, hangs, is killed; control loop stops | every command expires: duty 0 at its deadline (2 s after the report; device cap 3 s) | device | off ≤ 2.25 s after the last report answered (test: 2.15 s); +≤ 2 s × 2.7 °C/s ≈ 5 °C |
| link lost / USB unplugged / DTR drop / CAN node id dropped or replaced (ASSIGN of another id) | `host_link_lost`: heaters off at once; host-loss timeout (5 s) as second line | device | at once (session change; on the RP2040's USB a pulled cable is a suspend, which ends the session after 3 ms of idle bus, "RP2040 firmware" below); ≤ 2.25 s if the link dies silently (always so on CAN: a pulled cable, a stopped host or bus-off has no event; heater deadline and host-loss timer act from `Device::tick` (thermal slot every 4th motion tick, host watch every 8th: +400/+800 µs in a G0 burst image at 10 kHz, +200/+400 µs at 20 kHz on the H723, +800 µs/+1.6 ms in a 5 kHz timed image), fw-core test `dead_can_link_heater_deadline_and_host_loss_still_act`) |
| host never configured the heater / wrong channel | heater refuses commands until `HeaterConfig` binds a channel and limits | device | never on |
| control bug or wrong target drives too hot | `raw_hot` (= `max-temp`): `OverTemp` fault, all heaters off, power cut-off hook | device | ≤ 250 ms after the reading reaches `max-temp`; the host refuses targets above the heater's own `max-target` (config, strictly below `max-temp`) |
| sensor open (wire broken, connector out) | range check: reading colder than `min-temp` → `SensorRange` (or `SensorJump` mid-report) | device | ≤ 250 ms (test 190 ms) |
| sensor shorted | range check: hotter than `max-temp + 40 °C` → `SensorRange` | device | ≤ 250 ms (test 190 ms) |
| loose contact, glitches | jump check: change of more than 20 °C-equivalent between reports → `SensorJump` | device | ≤ 250 ms |
| sensor fell off the block / heater disconnected (the classic runaway) | duty ≥ 90 % for `device-window` (default 30 s hotend, 90 s bed, whatever `heating-window` is set to (K-779); device cap 120 s) without the reading moving 2 °C hot-ward → `HeatingStalled` | device | 30 s; test: block 254 °C from 200 °C at fault |
| same, at temperature | host "falling while heating": after 5 s (bed 15 s) of continuous ≥ 90 % duty, a reading 3 °C (bed 2 °C) below its peak since → fault | host | see "Worst cases" below: hotend 200 °C target → block max 214 °C, 260 °C → 265 °C (model 269 °C); bed 60 → 62 °C, 110 → 112 °C |
| same, from cold / heater disconnected | host "not heating" (20 s at ≥ 90 % without +2 °C), "temperature lost" (30 s more than 15 °C below a reached target), "falling while heating", model divergence (block + first-order sensor lag = `dead-time` run continuously; a window of max(20 s, 2 × lag) measuring < 20 % of a predicted rise ≥ 10 °C; 20 % from the error analysis: worst healthy ratio 0.26 over gain/τ ±30 %, lag ×0.5..2, both lags) | host | disconnected: 7.5 s (lag 2), 38.7 s (lag 15) |
| sensor reads low/high since calibration (wrong pull-up or type, partial contact) | model controller only: once settled (300 s after the target is reached, bed 600 s; "Heat soak" below), mean hold duty over 60 s (bed 120 s) outside the model's band × 1.1 is a warning (once per target), × 1.3 a fault ("Filament heat" below for a print), the band allowing an ambient error of ±15 °C (`AMBIENT_TOLERANCE`; off where target − (ambient + 15) < 30 °C); the model's `ambient` is configured (default 22, calibration records it) | host | 2130 Ω vs 4700 Ω (50 °C low at target 200): warning; 1200 Ω (90 °C low): fault after 485 s (lag 2), 573 s (lag 15), of which 300 s settling; bang-bang and PID NOT detected |
| NaN in a reading, the controller output or its state | host fault, heaters off (not a silent zero) | host | next report |
| ADC or its task stalls (stale value) | no new conversion in two reports → `SensorStale` | device | ≤ 500 ms |
| ADC frozen (bit-identical raw sum while the heater is on) | `SensorStuck` after `stuck-time` (60 s; may not be off). This is a frozen-ADC check only: real ADC noise makes a detached sensor's sums differ, so it is NOT a detachment check | device | 60 s |
| heater switch shorted (stuck on) | host "stuck on" (three rules, any one faults; see "Stuck on" below): with duty 0, after a `stuck-grace` settling time (20 s, bed 60 s; at least 10 s), (1) *rate*: a rise of `stuck-rise` (10 °C) within a sliding window of `stuck-grace`; (2) *above target*: a target set, the temperature `stuck-rise` above it and `stuck-rise` above its minimum since the settling time ended (or since the last target change); (3) *passive ceiling*: the temperature above `passive-ceiling` (75 °C, hotend and bed) and `stuck-rise` above that minimum → machine fault. Outside warming of an idle heater faults none of them (it stays under the ceiling and climbs slower than the rate). The device then reaches `OverTemp` at `max-temp` only if the short's equilibrium is above it; `power_cutoff` drives nothing (K-36), so the report is the protection. Gaps: "Stuck on" below | host + device (+ relay hook) | host 21-22 s at 200 °C, 24-25 s from cold; bed shorted at hold 60/80/100 (Ender-like): 102/149/507 s; table below |
| any other device fault (motion, protocol) | any latched fault ≥ `StopMotion` turns every heater off and **disarms** it; commands refused while latched and, after `ClearFault`, until the heater is configured again (the host's `recover` re-arms deliberately), so a stale `heater/set` arriving after the clear does nothing (test) | device | at once |
| any machine fault (host side, e.g. aborted move) | `fault_lost` sends duty 0 to every heater before the halts; device deadline as backstop | host | one message; ≤ 2.25 s if lost |
| firmware panic | panic handler forces heater and PWM output pins inactive (`SAFE_LEVELS`), then the IWDG resets | firmware | at once |
| HardFault (not a panic), unhandled exception/interrupt | `HardFault` and `DefaultHandler` (`unsafe` by signature, required by cortex-m-rt; `decisions.md` "`unsafe` register") force the same safe levels, then halt; IWDG resets if running | firmware | at once |
| motion interrupt dead (SysTick stopped, fw-core wedged) with a heater phase on | layer 1: IWDG not fed → reset; layer 2: the supervisor task sees the motion-tick counter frozen for 100 ms, forces the safe levels by register writes on every period and latches `MotionStalled` (heaters disarmed); if the tick resumes nothing heats until the host clears and re-arms (in a precise-ring image the step event interrupt stays stopped until reset: the first steps after the clear latch `InternalError`, `docs/motion.md`), and fw-core re-asserts every heater and PWM output level at every ADC sample (15.6 ms), so a forced-off heat-sink fan comes back on (fw-core test of the stall → resume sequence) | firmware + device | 100-150 ms (layer 2); ~0.5 s (IWDG) |
| executor/supervisor stuck while the motion interrupt runs | layer 1: IWDG not fed → reset; layer 2: the motion interrupt sees the supervisor beat frozen for 300 ms → `SupervisorLost`, every heater off and disarmed | firmware + device | ≤ 350 ms; ~0.5 s (IWDG) |
| motion interrupt too slow (body near or over its period) starving the executor | the interrupt wrapper's overrun guard: 8 ticks in a row at >= 7/8 of the period, or a 64-tick window at >= 7/8 of its wall time → heater, PWM output, driver and STEP pins forced safe by register writes, `TickOverrun` (Shutdown) latched until reset (heating and configuration refused), then the interrupt only counts ticks and re-forces the safe levels every tick; the executor and USB run again. After a trip the device runs safe forever (the IWDG stays fed, host loss has nothing left to do); only a reset or bootloader entry ends it. A single tick that never returns: layer 1 only (IWDG) | firmware + device | ≤ 8 ticks x the tick cost (0.4 ms at the period), or one 64-tick window (3.2 ms) |
| no hardware watchdog in the image (built with `firmware { watchdog #false }` / `watchdog "off"`; every image has it by default) | fw-core refuses `heater/cfg` (`NoWatchdog`): the board moves but cannot heat; override only at build time (`heat-without-watchdog "1"`) AND in the printer config (`heat-without-watchdog #true`), with a bring-up warning | device + host | never heats |
| reset (IWDG, button, power) with a heater connected | pins are hi-Z from reset to the first instruction of `main`, which now drives every `SAFE_LEVELS` pin inactive through the PAC before `embassy_stm32::init` (which can hang on a dead HSE); every heater starts unconfigured | firmware | reset to `main`: cortex-m-rt first copies `.data` and zeroes `.bss`, a few ms at the reset clock; the gate is held only by the board's pull-down meanwhile |
| reboot into the bootloader (1200-baud touch, `kiseki/bootloader/enter`) | fw-core turns every heater off when it accepts the request; `all_off` forces the pins inactive before the reset | device + firmware | at once |
| host shutdown, Drop, SIGINT/SIGTERM | `Machine::shutdown` / `Drop` send duty 0 to every heater before the halts (the CLI signal handler calls `shutdown`); SIGKILL: the deadline and the USB session end | host (+ device) | at once; ≤ 2.25 s |
| machine Faulted for a long time | while Faulted the host sends only duty 0 (no control); the liveness service keeps devices alive but never re-enables a heater; the 10 min faulted release (drivers) does not touch heaters, which are already off (test: 11 min Faulted, never on) | host | – |
| boot | heater and PWM output pins inactive from the first instructions; never on before a configured, armed, commanded heater; `active-low=` is required on every board `heater`/`pwm-output` (no silent default polarity) | firmware + board loader | – |
| weakening limits (host bug) | while a heater is on (duty > 0), a new configuration may not loosen any limit (`WouldWeaken`); a tighter one applies with the duty kept; while it is off (duty 0, also after a session ended with the configuration kept), a new configuration replaces the old one outright: the heater state is reset as if never configured, so its sensor checks restart (fresh runaway window, jump, stuck and stale checks; the pin level is reconciled to off at the next PWM step), then the new limits apply and arm it (K-628; there is no separate release request); device caps: runaway window ≤ 120 s, stuck rule on, jump ≤ ¼ of full scale, command hold ≤ 3 s, ADC ≤ 12 bit | device | – |
| hotend heat creep | heater-linked fan held at least at its `on-duty` of `max-power` (default: `max-power`) by the device while the sensor is above `on-above`, with or without the host (also the host rule); an `on-duty` x `max-power` that rounds to 0 is refused at load and a link duty of 0 by the device, so the link always drives the fan at a nonzero duty (whether that duty spins the fan is the user's choice of `on-duty`) | device + host | per report |
| hardware-PWM output in any of the forced-safe rows above (panic, HardFault, stall layer 2, tick overrun, bootloader entry, reset) | the same `force_safe_levels` / `all_off` call also sets every hardware-PWM output's compare to 0 and issues an update event: the timer output is inactive at once (the pin follows the timer, so the BSRR write alone would not reach it); after a reset the timer is reset with the chip and the pin is a GPIO output again (`safe_outputs_early`) | firmware | at once |
| the same rows on the RP2040 | "RP2040 firmware" below: the pad override (terminal) and compare 0 on the PWM slices (recoverable) | firmware | at once; a hardware-PWM fan forced recoverably from its slice's next wrap |

**Not covered:**

* A **shorted MOSFET / welded SSR without a safety relay**: the device can
  only fault, report and call `Thermal::power_cutoff`, which drives nothing
  yet; the heater keeps heating until the thermal fuse (if fitted) or the
  user's power switch. PS-ON as the heater power relay is K-36; until then
  it stays hi-Z.
* A **sensor that reads plausibly but wrong** (wrong type in the config,
  degraded thermistor): no rule can see it; verify at room temperature
  and against an independent thermometer (hwtests 51, 55).
* A **sensor detached from a hot block** cooling slowly while the heater
  runs below 90 % duty: the device rule needs ≥ 90 %; the host "temperature
  lost" rule covers it (30 s).
* **No watchdog, no heating** is a refusal, not a protection: with the
  build-time override a dead motion interrupt is covered only by layer 2
  (the supervisor task forcing the pins), a full hang (both contexts
  stuck, interrupts masked) by nothing; a HardFault still forces the pins.
* **The watchdog is on by default in every image**, every chip and
  bootloader, the RP2040 included; an image built with `watchdog #false`
  cannot heat (table above). The reset into Katapult stops the IWDG on the
  SKR Mini E3 V3.0; RM0468 Rev 3 does not settle it for the H723. If the
  IWDG survived the reset on a board, Katapult would be reset during a flash
  (recovery in `docs/katapult-interface.md`).
* **A thermal fuse or another hardware cut-off is REQUIRED for unattended
  use**: everything here is firmware on the same chip that drives the
  heater; a shorted switch, a chip that stops with a pin stuck, or a
  firmware bug in this code are beyond it.
* **Partial sensor contact** (sensor half out of its bore, poor paste):
  reads low; detected only by the model consistency rule (model controller
  with a calibrated model: a warning, a fault only when far off); with bang-bang or PID not at all.
* **Overshoot past `max-temp` on detachment**: `max-temp` bounds the
  reading, not the block. The block overshoots the target by ≤ 15 °C
  (hotend) in the simulator; a real thermistor in air cools more slowly than
  the simulator's 2 s sensor lag (EPCOS: ~15 s time constant in air), so
  detection takes longer and the overshoot is larger on hardware. Without
  the host (device rule only) the bound is the 30 s window: ~306 °C at a 260
  °C target.
* **Reset hi-Z window**: between reset and the first instructions of
  `main` every pin floats; a heater gate is then held only by the board's
  pull-down (fitted on the SKR's MOSFET gates per schematic).
* **Ambient / enclosure**: the models assume a fixed ambient; an enclosure
  heating up changes the hold duty (model consistency may fault; bang-bang
  unaffected).
* **Fan failure** is not detected (no tachometer; K-39); the controller
  compensates a failed part fan (test), a failed heat-sink fan is
  undetected heat creep, not a fire hazard.

**Faulted release** (`machine { faulted-release-timeout }`, default 10
min): it releases the motor drivers of a machine left Faulted. Heaters
were turned off when the machine faulted and stay off while Faulted; the
timeout changes nothing for them.

**Idle heaters disarmed by the device** (host-loss expiry or a
disconnect with nothing running raise no fault): the report carries an
`armed` mask; the host re-arms a disarmed heater deliberately when the
user sets a target (`Machine::set_temperature`).

**False-trip probes** (`kiseki-thermal/tests/robustness.rs`, bang-bang
and model, lag 2 s and 15 s, no alarm in any): part fan to 100 % at a
210 °C hold; ambient step 42 → 22 °C; filament load (loss × 1.6 for
20 s); 600 s hold incl. the bang-bang sawtooth; 150 → 250 °C step at
saturated duty; bed 60 and 110 °C for 900 s; ambient 10, 22, 45, 60 °C
with the model's ambient right, and 22 °C configured within ±15 °C of
the truth.

**Watchdog note**: the ADC task's busy waits are about 11 µs per channel
per millisecond and nothing in the thermal code blocks the executor
longer, so it cannot starve the IWDG supervisor.

### Single-failure coverage

| single failure | stops the heater | bound |
|---|---|---|
| host process dies / hangs | device deadline | ≤ 2.25 s |
| link dies (USB unplug) | device disconnect handling (on the RP2040: the USB suspend a pulled cable causes) | at once (RP2040: about 5 ms, 3 ms of idle bus plus the link task's latency); CAN: no event, heater deadline, ≤ 2.25 s |
| link dies silently | device deadline; host-loss timeout | ≤ 2.25 s; 5 s |
| control or target bug | device hot limit; host target check | ≤ 250 ms at max-temp |
| sensor open/short/glitch/ADC stall | device range/jump/stale rules | ≤ 0.5 s |
| sensor detached at temperature | host falling-while-heating; device runaway | ~6 s (hotend), 15 s (bed) sim; 30 s device |
| sensor reads low (wrong pull-up) | host model consistency (model controller only) | a warning up to about 40 % more duty than the model's (about 70 °C at a target of 200), a fault above, 5 to 9 min after the target is set, 2 min once it has settled; bang-bang: none |
| switch shorted | nothing can switch it off; host "stuck on" report (three rules; gaps in "Stuck on"), device `OverTemp` if the short's equilibrium reaches `max-temp`, cut-off hook (no output yet) | thermal fuse required |
| motion interrupt dead | supervisor layer 2; IWDG | 100-150 ms; 0.5 s |
| executor dead | motion-interrupt layer 2; IWDG | ≤ 350 ms; 0.5 s |
| HardFault / unhandled exception | handler forces pins | at once |
| panic | panic handler | at once |
| init hangs (dead HSE) | pins already driven inactive before init; IWDG | – |
| same failures in an override build without IWDG | as above minus the IWDG; full hang: none | – |

### Stuck on (shorted switch)

Three host rules, all with duty 0 and only after the heater has been at
duty 0 for `stuck-grace` (the settling time: the overshoot after a
switch-off is over by then). Any one faults `StuckOn`
(`kiseki-thermal/src/monitor.rs`, user decision 2026-12-06):

| rule | faults when | catches |
|---|---|---|
| rate | the temperature rose `stuck-rise` within the last `stuck-grace` s | a fast climb from anywhere: a full short of a hotend or a strong bed, cold or hot |
| above target | target > 0, temperature ≥ target + `stuck-rise`, and ≥ `stuck-rise` above its minimum since the settling time ended or the target last changed | a short while a target is held (the switch fails during a print) |
| passive ceiling | temperature > `passive-ceiling` and ≥ `stuck-rise` above its own minimum since the settling time ended (a target change does not restart it) | a slow climb above the hottest the surroundings can make the heater: a weak bed shorted cold, a short after switch-off from print temperature, a partial short |

The minimum, not "not falling", is the reference of the last two: a
heater cooling to a lowered target makes a new minimum at every sample,
so it never counts, and the reference needs no noise threshold. Each
rule keeps its own minimum, and both restart when the duty goes above 0.
The above-target rule's minimum also restarts at each target change, so
a low target set on a heater already warmed from outside counts from the
temperature at the change. The passive-ceiling rule's minimum does not
depend on the target and survives target changes: a short that began
while a target was held is still reported after the target is set to 0,
ramped down or set again and again (`target_changes_after_a_short_do_not_hide_it`:
the Ender-like bed shorted at hold 100 and switched off 30 to 480 s
later, or ramped down 5 °C every 30 s, faults after 507 s as without
the change; the hotend with f = 0.4 switched off 120 or 200 s after the
short faults after 288 s; targets toggled by 1 °C or ramped down 1 °C at
a time: Ender-like bed at hold 80 149 to 219 s, hotend f = 0.45 at hold
240 86 to 87 s). A heater cooling after a target change still cannot
trip it: it makes a new minimum at every sample.

`passive-ceiling` (runaway key, °C, default 75 for hotend and bed, an
explicit value 60..500 (an idle nozzle in a 35 °C room warmed 15 °C by
the bed reaches 50 °C, and a ceiling there faults it on noise), at most `max-temp` - `stuck-rise`; a default above
that bound is lowered to it, an explicit value above it is refused). What the default rests on:
the idle hotend over a 110 °C bed reaches 52 °C in the simulator, with
its plant ambient following the bed (22 + 0.35 × (bed - 22), an
assumption: `kiseki-machine/tests/integration/thermal.rs::bed_heat_soak_does_not_fault_the_idle_hotend`),
a margin of 23 °C. A chamber heater (`kind "chamber"`)
takes the bed's defaults and reads chamber air, which the bed can warm to
about 60 °C in an enclosure; 75 keeps it clear. The bound
`max-temp` - `stuck-rise` lowers that default on a chamber heater with
`max-temp` below 85 (the config warns): at `max-temp` 70 the ceiling is
60 °C, inside that range, so a chamber heater needs `max-temp` at least
its passive chamber temperature + `stuck-rise`. **An enclosed printer
whose chamber passes about 50 °C** (a heated chamber, a long 110 °C soak)
can warm an idle hotend past 75 °C: raise that heater's
`passive-ceiling` (for example 100). Below the ceiling only the rate rule
applies, so the rate threshold `stuck-rise` / `stuck-grace` (hotend
0.5 °C/s, bed 10 °C/min) is the margin against outside warming there: a
step of the surroundings of ΔT faults the rate rule only if
ΔT × (1 - e^(-`stuck-grace`/τ)) ≥ `stuck-rise`, τ the heater's own time
constant. For a hotend that is a step of at least 139 °C at τ = 224 s
(the simulated hotend), 80 °C at τ = 150 s, 55 °C at τ = 100 s: a small
block with a strong heat-sink fan has the smaller τ and the smaller
margin.

Detection with the defaults (`kiseki-thermal/tests/stuck_on.rs`, 4 Hz,
noise ±0.1 °C, bang-bang; seconds after the short, sensor temperature at
the fault). "Ender-like bed": 220 W, 680 J/K, 2.32 W/K (full-power
equilibrium 117 °C, below the Ender's `max-temp` 120); "big bed": 250 W,
1500 J/K, 2.4 W/K (126 °C); hotend: 40 W, 15 J/K (a short passing a
fraction f of full power settles at 22 + 597 f °C):

| short | detected by | after | at |
|---|---|---|---|
| Ender-like bed, cold, idle | rate | 38 s | 32 °C |
| big bed, cold, idle | passive ceiling | 454 s | 75 °C |
| Ender-like bed, at hold 60 / 80 / 100 | above target, passive ceiling | 102 / 149 / 507 s | 75 / 93 / 114 °C |
| Ender-like bed, hold 100, off, short 30 s later | passive ceiling | 198 s | 104 °C |
| big bed, at hold 60 / 80 | above target, passive ceiling | 164 / 221 s | 75 / 94 °C |
| hotend f = 0.5 / 0.45 / 0.4, at hold 240 | above target, passive ceiling | 59 / 86 / 288 s | 261 / 259 / 256 °C |
| hotend f = 0.5 / 0.45 / 0.4, 5 s after switch-off from 250 | passive ceiling | 49 / 74 / 270 s | 260 / 258 / 256 °C |
| 12 W hotend, at hold 150 | above target, passive ceiling | 64 s | 162 °C |
| 40 W hotend full short, cold (machine simulator) | rate | 24-25 s | |
| 40 W hotend full short at 200 °C (machine simulator) | rate | 21-22 s | |

With the ceiling raised to its maximum (bed 110 °C at `max-temp` 120,
hotend 265 °C at 275), the held shorts above are caught in the same
times by the above-target rule (`held_shorts_are_reported_with_the_ceiling_raised`).
Model divergence (model controller only) may fault some of them earlier.

**Not reported** by any host rule (the device's `OverTemp` stops them
only where the short's equilibrium reaches `max-temp`, which none of
these does by construction; otherwise only the thermal fuse, if its
temperature is below the equilibrium, or the user):

* A partial short whose equilibrium lies **below the temperature at which
  it starts**, or, while a target is held, below target + `stuck-rise`:
  there is no rise with duty 0. Held, the heater sits up to `stuck-rise`
  above its target with duty 0 (the status shows it). After a switch-off it
  cools to the equilibrium and stays there: the simulated hotend with
  f = 0.3 switched off from 250 °C stays at 201 °C with no report. The
  old rule (rise since the minimum) had the same gap. K-430
  proposes a "does not cool" rule.
* An idle heater (no target) with a short whose equilibrium is **at or
  below the passive ceiling** and climbs slower than the rate threshold:
  it settles at or below 75 °C (the configured ceiling).
* The part of a rise that falls in the first `stuck-grace` after the duty
  went to 0 (the settling time): the minimums start after it. Above a
  held target, a target changed again and again keeps restarting the
  above-target rule's minimum; the rate and passive-ceiling rules keep
  running, so such a short is still reported once it passes the ceiling.

**False faults** the rules can still give: a heater **held at a target
`stuck-rise` or more below what its surroundings make it** (a hotend held
at 40 °C while a 110 °C bed warms it from 40 to above 50 °C), by the
above-target rule; a target of 0 is the setting for that. An idle heater
warmed past its `passive-ceiling` by more than `stuck-rise` above its
minimum: raise the ceiling.

### Worst cases (simulator, virtual time, sensor lag 2 s and 15 s)

`kiseki-machine/tests/integration/thermal.rs::detachment_worst_cases`: sensor
detached after 60 s at the target (the detached sensor cools with the
same lag), bang-bang (hotend `lead` 5 s, bed 0) unless noted; the model
controller runs with `dead-time` = the lag. PID is caught as fast as the
model controller and no hotter (`robustness.rs::detection_at_both_lags`:
hotend 260 °C, 5.2 s, block 268 °C at either lag).

| heater, target | lag 2 s: fault after / block max | lag 15 s: fault after / block max |
|---|---|---|
| hotend 200 °C | 2.5 s / 206.2 °C | 6.0 s / 206.8 °C |
| hotend 260 °C | 4.2 s / 264.2 °C | 0.5 s / 259.1 °C |
| hotend 260 °C, model | 5.8 s / 268.5 °C | 9.2 s / 269.4 °C |
| bed 60 °C | 7.5 s / 62.2 °C | 16.7 s / 64.2 °C |
| bed 110 °C | 15.5 s / 112.2 °C | 12.7 s / 109.4 °C |

All by "falling while heating". Overshoot of the target, not a fault
(`kiseki-thermal/tests/robustness.rs::bang_bang_overshoot_table`, hotend
step 150 -> 250 °C, `max-temp` 275):

| bang-bang | lag 2 s | lag 15 s |
|---|---|---|
| classic (`lead 0`) | 255.6 °C | **276.2 °C (past max-temp)** |
| `lead 5` (hotend default) | 252.1 °C | 268.8 °C |
| `lead` = lag | 253.2 °C | 254.4 °C |
| sensor reading 50 °C low, target 200, no model | block 252-255 °C, no fault | block 254-265 °C (classic), 269 °C with lead 5 (machine test), no fault |

Bang-bang has a predictive switch-off (`lead`, off once `temp + rate x
lead` reaches the upper edge); it is meant for beds and first bring-up;
the **model controller is the recommended hotend controller** (calibrate
it). A reads-low check without a calibrated model is
**not** built: the full-power heating rate depends on the cartridge
(30-60 W), the block and the supply voltage by a factor of two or more,
and a rate "learned" at first heat-up is learned through the same
possibly wrong sensor, so any threshold wide enough to avoid false trips
misses a 50 °C error. That residual is the thermal fuse's.

Reads low with the model controller (4700 Ω in the config, target 200):
with a 2130 Ω board pull-up a warning (block max 250 °C at lag 2 s, 254 °C
at 15 s), with 1200 Ω a fault after 485 s (lag 2 s, block max 292 °C) and
573 s (lag 15 s, 290 °C).

**Motion policy on thermal faults**: thermal faults latch with severity
`StopMotion`: the device stops motion (drivers stay enabled so Z holds) and
the machine faults (halts every device). Printing without heat is
pointless and extruding cold grinds filament, so motion stopping on a
heater fault is the machine's policy, not a device necessity.

## PWM outputs: hardware timer or software

User decision 2026-11-30: a PWM output whose pin is on a usable timer
channel is driven by that timer's PWM output; software PWM stays for pins
without one and as an explicit choice; heaters stay on software PWM
(their resolution does not matter, and the safety argument relies on the
re-asserted software path). Software PWM edges fall on the thermal
chore's grid (a 100 Hz output gets 25 duty steps in a G0 burst image).

* **Board file** (`docs/board-definition.md`): `pwm-output "FAN2" pin="PB15"
  active-low=#false pwm="TIM15_CH2" pwm-hz=100`. The board loader checks
  the channel against a per-chip table transcribed from the datasheet
  (`crates/kiseki-board/src/timers.rs`; DS13560 Rev 6 Tables 13-17 for the
  G0B1, DS13313 Rev 5 Table 8 for the H723), one PWM output per channel, one
  frequency per timer. The firmware build (`kiseki_fw_support::tables::
  hw_pwm`) refuses a timer it uses itself (TIM2 device tick on both
  families, Embassy's time driver (TIM4 on the G0B1, TIM3 on the H723), TIM16 the G0's CAN nonce
  entropy), a timer it cannot drive (32-bit, basic or other timers: only
  16-bit TIM1, TIM3, TIM4, TIM8, TIM15, TIM16, TIM17 channels, never the
  complementary `CHyN` outputs) and a channel the timer lacks.
  `hardware-pwm #false` in the printer config's `firmware` node (`hardware-pwm "off"`) builds every PWM output on software PWM.
* **Timers per board**: TIM2 is the device tick on both families;
  Embassy's time driver is on TIM4 on the G0B1 (chip feature
  `time-driver-tim4`), which frees TIM3 for the SKR's FAN0/FAN1 (one
  frequency: same timer); TIM3 and TIM4 share the `TIM3_TIM4` vector, so
  the PWM timer set-up writes DIER 0 and never enables a TIM3 interrupt.
  The EBB36's fan pins have no usable channel (TIM2, or the complementary
  TIM15_CH1N: K-105) and run on software PWM. The board files name each
  output's `pwm=`.
* **Frequency and resolution**: `pwm-hz`, 10 to 50 000 Hz, default 100 Hz
  (the software path's frequency, so moving an output to a timer changes its
  resolution only). `kiseki_fw_support::pwm::Timing` takes the
  smallest prescaler that fits the period in 65 535 counts: on the G0
  (64 MHz timer clock) 100 Hz is divider 10 (PSC 9), 64 000 counts (duty steps
  of 0.0016 %); 25 kHz is 2 560 counts; 50 kHz 1 280. The timer clock is
  read from Embassy at start-up (H723: its APB timer clock); a frequency
  that leaves fewer than 256 counts falls back to software PWM with an
  error in the log.
* **Duty**: the wire's PWM duty (0..=65 535) unchanged; compare =
  duty x period / 65 535 rounded (divide-free, `pwm::compare`, exact for
  every duty: test); 0 -> compare 0 (never active), 65 535 -> compare =
  period (above ARR: always active), so 0 % and 100 % are exact. PWM mode
  1, compare preload on: a new duty takes effect at the next period start,
  so a change never cuts or doubles a pulse. Polarity from `active-low=`
  (CCxP). The heater link (held at its duty) works as for software-PWM outputs.
* **fw-core**: `Thermal::pwm_output_hw(output)` says the HAL drives the output by a
  timer; `ThermalCore::run` then hands it the effective duty through
  `Thermal::set_pwm_output_duty` on every change and re-asserts it at every ADC
  sample (15.6 ms), exactly where a software-PWM output's level is re-asserted.
  A hardware-PWM output never keeps the thermal chore busy (it is quiet once its
  duty is written). Same wire, same duty scale, same reports, same link
  behaviour; no kick or minimum duty exists on the device (host rules
  apply as before). Tests `hardware_pwm_fan_gets_the_duty_not_levels`,
  `hardware_pwm_fan_link_and_host_loss_as_software`.
* **Safety paths**: every path that forces outputs safe goes through
  `hal::force_safe_levels` or `BoardHal::all_off`, and both now call
  `board::hw_pwm_safe()` (compare 0 on every hardware-PWM channel, then
  an update event: inactive at once; register writes only, any context;
  before init the timer clock is off and the writes are ignored, the pin
  then still being a GPIO output): panic and HardFault handlers, the
  supervisor's stall layer 2 (repeated every period while stalled), the
  tick-overrun guard (repeated every tick after the trip), the lock-outs,
  bootloader entry (`all_off_masked` then `force_safe_levels`, then the
  reset). The terminal paths (panic, HardFault, unhandled exception,
  bootloader entry) go through `hal::force_safe_terminal`, which after
  that also switches every hardware-PWM output pin back to a plain GPIO
  output (`board::hw_pwm_park`; its output data already holds the
  inactive level), so the level there does not depend on the timer's
  configuration surviving a stray write; the recoverable paths keep the
  pin on the timer so the duty can be re-asserted (impl). Boot: the pin is driven inactive as a GPIO output first
  (`safe_outputs_early`, `hold_power_outputs!`), the timer is started at
  compare 0, and only then the pin moves to the timer, so it never
  glitches active. An output forced off by stall layer 2 comes back with the
  next re-assertion if the tick resumes, as a software-PWM output does.
  Unchanged on both paths: faults, host loss and session end turn heaters
  off, not PWM outputs (a heat-sink fan keeps cooling; tested for the hardware
  path).
* **Hang and watchdog**: a timer keeps running on its own. If the chip
  hangs with the motion interrupt dead and no IWDG (an image built with
  `watchdog #false`), a hardware-PWM output keeps its last duty; a software-PWM output stays at
  whatever level the pin had. For a fan or a light that is acceptable
  (neither is a heater; a running fan is the safe side for a hotend). With the IWDG, a
  reset stops the timer (peripheral reset) and the pin is hi-Z until the
  first instructions drive it inactive, as for every output. Behind
  Katapult with double-reset entry that hi-Z time includes Katapult's
  ~0.5 s wait (`docs/katapult-interface.md`; hwtest 174/174b). The PWM
  timers are not frozen under a halted debugger (no DBGMCU freeze bits): a
  hardware-PWM output keeps its duty while the core is halted.
* **Bench**: `test-pwm-outputs` replaces the board's PWM outputs by free
  pins for measurement (`fw/README.md`); `ks-device pwm <index> <duty>`
  sets one raw. A test-PWM-output image reports its own build hash
  (`test-pwm-outputs` mixed in), so a printer config's bring-up refuses
  it. Bench results: hwtest 174.

## Bound fans

Keys and defaults: `docs/config.md` "Heaters and fans".

A fan is manual (M106 / `set_fan`), heater-linked (`heater` + `on-above`)
or bound to a rule that sets its duty; a bound fan refuses manual
commands and is not counted by `M106 P<n>`. One rule per fan (checked at
config load).

`max-power` is a hard limit on every path of a fan, the heater link and
the device's backstops included, and every duty of a fan (set, held,
reported) is a fraction of it (user decision 2026-12-11). The host scales
every duty it sends by it, and the device enforces it on its own: the
host sends it at bring-up as `PwmConfig::max_duty` (`duty16(max-power)`,
LEDs likewise), and fw-core clamps every commanded duty and the link's
held duty to it (`PwmOutputState::effective`), with or without the host.

### Heater-linked fans (`heater`, `on-above`, `on-duty`)

A heat-sink fan: held on while its heater is at or above `on-above`.

* **Held duty**: while held on the fan runs at `on-duty` x `max-power`,
  or at its set duty (M106) if that is higher: the link is a floor, it
  never lowers what was set. Below `on-above` it is a manual fan.
* **Where**: the host rule (`Peripherals::process`, `FanRt::want`) at
  every thermal report of the fan's device, from the host's reading; and,
  when the heater's sensor is on the fan's device, the device link: the
  host sends `PwmConfig { link: FanLink { channel, rising, raw_on, duty }
  }` at bring-up with `duty` = `on-duty` x `max-power` x 65 535, and
  fw-core drives the output at the higher of that and the commanded duty
  while the raw reading is at or hot-ward of `raw_on`
  (`PwmOutputState::effective`), checked at every ADC sample and kept with
  the host gone (fans have no host-loss rule). Reported as `forced`
  (`outputs_forced`).
* **Failed sensor**: with no reading, or one outside the heater's valid
  range, both rules hold the fan on. An open NTC and a shorted RTD read
  cold, but the heater may still be hot.
* **Refused at load**: `on-duty` 0 or a product `on-duty` x `max-power`
  that rounds to a device duty of 0 (the link would hold nothing), above
  1, or without `heater`; `heater` without `on-above` and the reverse.
  The device refuses such a link too (`BadLimits`): a malformed host
  message cannot arm a link that holds nothing.
* **Reported**: `duty` while held is the held duty (`on-duty`, or the set
  duty if higher), `set_duty` what was set, `heater` the linked heater.

### Fans that follow the motors (`with-motors`)

User decision 2026-11-30. For an electronics-bay fan over the stepper
drivers.

* **Where**: host side (`kiseki-machine/src/peripherals.rs`, the fan loop of
  `Peripherals::process`). The host enables and releases drivers in normal
  operation (the device also releases them on host loss, a `Shutdown`
  severity fault and bootloader entry), and a fan has no deadline on the
  device, so the rule needs no device support and no wire change. The
  machine tracks per stepper whether **the driver is energised**
  (`Peripherals::motor_on`), not whether this session enabled it:
  * seeded at connect from what each device reports (`GetPosition.enabled`),
    so a host that restarts inside the device's host-loss timeout and
    finds the drivers still holding starts the fan on; a motor whose state
    cannot be read counts as energised (fail safe: fan on);
  * set before an `enable` request is sent (a request whose reply is lost
    may still have energised the driver) and cleared only by a confirmed
    release: `disable`, the shutdown/drop release, the faulted release's
    confirmations, `configure`'s release (and its read of an already
    released motor; every stepper, with or without a `driver` node) and
    `recover`'s position read-back (which also sets it where the device
    holds the drivers).
  The fan is evaluated at every thermal report of its device (250 ms), so
  it starts within one report of the enable. It follows the drivers, not
  prints: homing, jogging and holding count. Its duty is sent again every
  `FAN_REFRESH_S` (5 s) and after a failed send (every fan: `PwmSet`
  has no acknowledgement, so a lost message or a device that lost its fan
  state is repaired within 5 s; a failed send is repeated at the next
  report).
* **Machine fault**: a host-raised fault keeps the drivers enabled (so Z
  holds) and the fan therefore keeps running; it stops `off-delay` after
  the faulted release (default 10 min) has released them and the release
  is confirmed, or after `recover` + `disable`. Where the device itself
  released the drivers (`Shutdown`-severity faults) or the link is lost,
  the fan still runs on until a release is confirmed (never, for a lost
  link or `faulted-release-timeout "off"`): harmless, it cools nothing
  that is on.
* **Shutdown / drop of the machine**: the motors are released and the fan
  is sent its idle duty at once (no off-delay: nobody would end it). If a
  release failed, that fan is left running.
* **Host loss** (process killed, link dead): the fan keeps its last duty
  for good; fans have no host-loss rule (as every fan). The device
  releases the drivers at its host-loss timeout (`host-loss-timeout`,
  default 5 s, up to 24 h), so a fan left running cools drivers that are
  off: harmless; the fan is never off while the drivers are on, for any
  timeout. A fan that was idle stays
  idle while nothing is enabled. Device resets start with the fan off.
* **Device-side enforcement** (the fan on whenever the device itself has
  a driver enabled, e.g. a host that enabled the motors and then died
  within the host-loss timeout): not built. A dead host leaves the fan in
  its last state, which is on if it had enabled the drivers; a restarted
  host seeds the state from the device (above).
* Tests: `kiseki-machine/tests/integration/periph.rs`; hardware:
  hwtest 179.

### Temperature sensors without a heater (`temperature-sensor`)

A board `thermistor` input read for display and for `cool` fans. Nothing new on the device: every
ADC channel is in every thermal report already; the host converts with
the sensor model (`Peripherals::sensors`, `Machine::sensors()`). The device
checks nothing on such a channel (its range, jump and stale rules belong
to heaters), so a failed sensor is a **host warning**, never a fault: a
reading outside `min-temp..max-temp` or a missing conversion makes the
sensor's temperature unknown, with one warning on the change and one when
it reads again (`Machine::take_thermal_warnings()`, also on stderr).
Names are shared with heaters. Only the first four thermistors of a
board are reported (`MAX_WIRE_ADC`). The MCU's internal temperature
sensor is not a source (K-114).

### Fans that keep a sensor cool (`cool`)

User decision 2026-11-30 (the feature, and that a temperature which does
not fall must never abort). For MCU, driver and electronics-bay cooling.

* **Law** (`kiseki_thermal::cooling::CoolingFan`): reverse-acting and
  proportional. Off below `min-temp`; `min-duty` at `min-temp` rising
  linearly to `max-duty` at `target` and above; once running it stops only
  below `min-temp - hysteresis` (noise of ± 0.8 °C around `min-temp`
  switches it once: test). All duties are scaled by the fan's `max-power`.
  Why not the heater model or a PI: the heater controller needs an
  identified plant and an actuator that adds heat; a cooling loop's plant
  changes with the load it cools (the drivers' current), an integrator
  winds up whenever the fan cannot reach the target, and nothing here
  needs the reading held exactly. The band needs no tuning and cannot
  wind up; the reading settles where the fan's cooling balances the heat,
  somewhere inside `min-temp..target`, or above the target at `max-duty` if
  the fan cannot do better. A PI option is parked (K-113).
* **Never a fault for not cooling**: the fan has no runaway monitor, no
  "not cooling" rule and no time limit. Test: 10 W into the bay with a
  dead fan holds 72 °C against a 45 °C target for 5 min with the fan
  commanded at full and the machine not Faulted.
* **Sensor failure**: no reading (open, shorted, ADC stalled; for a
  heater's sensor: no conversion) → the fan runs at `fault-duty` (default
  full) with a warning; back to the law when the reading returns. Not a
  machine fault and not a print abort (user, 2026-11-30). Two timing
  rules for a sensor on **another device** than the fan: the fan waits up
  to `COOL_START_WAIT_S` (2 s)
  for the first report of the sensor's device before it counts the
  sensor as failed (no warning and no burst at full speed at start; a
  device that never reports then does count as failed); and a reading
  that no new report has refreshed for `COOL_STALE_S` (1 s) counts as no
  reading (a silent sensor device, e.g. a lost link, must not leave the
  fan computing on the last value).
* **`max-temp`** (optional, default none): the one explicit protection. A
  reading at or above it for 1 s (`MAX_TEMP_HOLD_S`, four reports, so one
  noisy report cannot stop a print; the hold counts time **with
  readings**: each reading adds at most `MAX_TEMP_HOLD_STEP_S` (0.5 s),
  so a gap in the reports does not count as time above the limit and the
  first hot reading after a gap cannot trip it; a reading below the limit
  resets it; a missing reading neither advances nor resets it, so an
  intermittent sensor that reads hot between drop-outs still reaches it)
  raises a thermal alarm: machine fault,
  heaters off, motion halted, as for any thermal alarm; the fan keeps
  running at full. Default off because a warm electronics bay is not a
  hazard the firmware can remove by stopping (the drivers go on holding),
  and the user asked for no abort; set it where stopping is wanted
  (user, 2026-11-30). It must lie above `target` and inside the sensor's range.
* **Where and host loss**: the law runs on the host at every thermal
  report (250 ms). The device gets a **backstop** when it reads the
  sensor itself (sensor and fan on one device) **and the host's own law
  can reach full duty** (`max-duty` 1 and `max-power` 1): the existing
  `FanLink` with its threshold at `target + 5 °C`
  (`COOL_BACKSTOP_ABOVE_TARGET_C`), so the device forces the fan to full
  duty while the reading is that hot, whatever the host does and with the
  host gone; it is shown as `forced`. The device link has no hysteresis
  and the backstop holds full duty, so for a **capped
  fan it is not armed**: armed, it overrode the cap and hunted (a
  fan it is not armed**: armed, it would override the cap and hunt
  around `target + 5 °C`. A capped fan keeps the user's cap: the reading
  may settle above the target, and with the host gone the fan keeps its
  last duty. A proper fix needs a hysteresis in the device's fan link
  (fw-core, wire): K-118. `max-duty` is
  therefore a hard cap for the host law and, when it is below 1, for the
  whole fan. Below that, with the host gone, the fan keeps its last duty
  (fans have no host-loss rule); the device releases the drivers and
  turns the heaters off at host loss, so the heat sources stop. Sensor
  and fan on different devices, or a capped fan: no backstop (last duty
  only). An open
  NTC reads cold, so the backstop does not cover a failed sensor with
  the host gone.
* **Machine fault**: fans keep being controlled while Faulted (the fan
  loop runs with heaters held at 0).
* A fan has one rule: `heater`, `with-motors` or `cool`; a bound fan
  refuses M106 / `set_fan` and is skipped by `M106 P<n>`. The whole band
  (`min-temp - hysteresis` to `max-temp`, or `target`) must lie inside what
  the sensor can report, or the config is refused.
* Simulator: every `temperature-sensor` gets a plant
  (`sim::ELECTRONICS_PLANT`: 10 W at full `ext_heat`, 50 °C rise, 250 s,
  a full fan quadruples the loss), warmed through `SimThermal::ext_heat`
  and cooled by the `cool` fan naming it. Tests:
  `kiseki-thermal/src/cooling.rs`, `kiseki-machine/tests/integration/periph.rs`. Not
  hwtest 180.


## RTD converters

A PT100 or PT1000 on a MAX31865 is read over SPI by an `rtd` node, which a
heater or `temperature-sensor` on the same device names as its `sensor`:

```kdl
spi-bus "rtd" from="tool:SPI1-BUS"
rtd "nozzle-rtd" from="tool:PT100" bus="rtd" { wires 2; }
heater "hotend" output="tool:HE0" sensor="nozzle-rtd" { sensor-type "pt100"; /* ... */ }
```

A module wired to the board is
`rtd "<name>" kind="max31865" cs="main:@PC9" bus="rtd" { wires 3; reference-ohm 430; }`.

| Child | Default | Meaning |
|---|---|---|
| `wires` | required | 2, 3 or 4, as wired; the jumpers or switches at the chip must match |
| `reference-ohm` | the board file's; required for a module | the reference resistor: about 430 Ω for a PT100, 4300 Ω for a PT1000 |
| `mains-hz` | 50 | mains frequency the chip's filter rejects, 50 or 60 |

`wires` and `mains-hz` are built into the image; `reference-ohm` is the
host's and needs no new image.

A converter feeds one heater or one `temperature-sensor`, as a thermistor
input does; a second node that names it is refused. So are two `rtd` nodes
on one converter or one chip select.

**Channels.** The thermal report has four channels. On a device with an
`rtd` they are the thermistor inputs the config uses, in the board file's
order, then the converters in config order; more than four is refused with
their names. An input nothing uses takes no channel, so the Octopus and the
Manta M8P, with five inputs, can have a converter. The selection is built
into the image (build option `thermistors`): using another thermistor on
such a device, or no longer using one, needs a new image, and the host
refuses the old one. With `--allow-firmware-mismatch` it goes on, and a
heater may then be regulated and limited by another sensor: the warning says
so when the config or the image has a converter. A channel the image does
not have is an error all the same. An image with a converter reports a
firmware version that ends in `-rtd`. A device without an `rtd` reads all its thermistor
inputs, in the board file's order.

**The bus.** It is bit-banged on the wires of the board bus, or on three
pins (`sck=`, `miso=`, `mosi=`). A device has one bus for its rtds beside
its other `spi-bus`, and the two share no wire. The board's accelerometer
may be on the rtds' wires: it names the same `spi-bus` ("With an
accelerometer on the wires" below). A bus whose wires also reach
the driver of a motor in use is refused, whatever driver that is: on many
boards the socket SPI lines are the address pins of a TMC2209 module. On an Octopus
all sockets share one set of wires, so a module goes on the pins of its SPI
header (`sck="main:SPI.8" miso="main:SPI.7" mosi="main:SPI.2"`), and on the
sockets' bus only when the board drives no motor.

The chip select of every other chip on the wires (an accelerometer, an SD
card, an unused driver or its socket) is driven high from the first
instructions of the firmware on, with the converters' own, so none of them
answers in a converter's place. A fault that forces the outputs safe leaves
these pins alone.

The core clocks each bit, at 1 MHz at most, in a task beside the ADC's. The
wait between edges is a loop whose length depends on the core, so on a
Cortex-M0+ or M4 the clock is about a third of that.
Motion interrupts it; it never delays motion. The firmware reads converters
on every chip family it runs on.

**With an accelerometer on the wires.** One bit-banged master serves both,
also where the accelerometer alone would have the chip's SPI, so it is read
at 1600 Hz at most. The two tasks take turns: a transaction, from chip select
low to high, runs without a pause, and after each one the other tasks run.
A reading therefore waits for at most one accelerometer transaction (under
0.2 ms) before each of its own, eight a cycle for each converter, whatever
the accelerometer does or answers. The cycle stays under 83 ms with one
converter and under 93 ms with four while the other tasks take no time;
their time adds to it, far short of the 0.75 s after which a channel is
stale. An accelerometer that is absent, has no sample, answers garbage or
holds MISO high or low while selected changes no reading. One that holds
MISO while its chip select is high takes the bus from the converters: they
read as silent, the heater goes off with `SensorStale`, and no wrong
temperature is published. One that does so only now and then is not caught
(below).

**Sensor types.** `pt100`, `pt1000`, or `points` whose resistance rises. The
sensor's resistance at `max-temp` + 40 °C (a `temperature-sensor`: at
`max-temp`) stays below 98 % of the reference.

**Faults.** The device checks a converter's readings with the same rules as
an ADC channel's. The driver publishes a reading only when the chip's
settings read back as written and two writes of the same cycle have shown in
the chip's registers: the start of the fault detection before the
conversion, and a changed pair of fault thresholds after it. Otherwise it
publishes nothing. It publishes the end of the scale when the chip's fault
bits stand in two cycles in a row, and a report with such a value in it
carries that value, not a mean. A cycle is under 83 ms (with four converters
and an accelerometer on their wires, 93 ms), not counting the time other
tasks take.

| Converter | Fault | On the simulator | Bound |
|---|---|---|---|
| open sensor, broken lead | `SensorRange` | 0.41 s | 0.75 s |
| shorted sensor | `SensorRange` | 0.41 s | 0.75 s |
| silent (no power, any bus wire dead, MOSI included) | `SensorStale` | 0.74 s | 0.75 s |

The bounds are three cycles or three reports of 250 ms, from the fault to
the heater output going off. After a start or a
reset the chip sits out one cycle while its bias settles. A reset in the
middle of a cycle leaves at most three cycles (0.25 s) between two readings;
`SensorStale` needs two reports in a row without one, so neither a start nor
a reset raises it.

These cases get past the checks:

* **Chip selects shorted together** (a solder bridge, or a second module
  wired to the first one's pin). Both converters take every write, so their
  settings read back right, and both channels publish the same mixture of
  the two readings, which can be colder than either sensor. A heater on one
  of them then overheats, and its limits read the same wrong value.
  `SensorJump` or a runaway rule may act, but neither is sure to. Two
  converters on one bus must show different temperatures when only one of
  them is warmed: check it by hand before the first heating. A single
  converter is not affected.
* **An intermittent MOSI wire.** Each time only the write that starts a
  conversion is lost and the writes around it arrive, that cycle publishes
  the chip's last reading again. This can happen in several cycles in a row,
  and after cycles that published nothing the reading can be older than one
  cycle. The chip's 1-shot bit, read back during the conversion, would show
  it, but only one of the two data sheets says that the bit stays set that
  long, so the driver does not rely on it.
* **MISO disturbed now and then**, for example by an accelerometer on the
  same wires that pulls it low while its chip select is high. A bit of a
  reading changes, the settings and both writes still show, and the wrong
  value is published; with a line pulled low it is colder than the sensor.
  The reading's two bytes have no checksum, so any chip or fault on the
  wires can do this.
* **A chip that no longer converts** but answers and takes every write. It
  repeats its last reading until `SensorStuck` (a `stuck-time` with the
  heater on) or a runaway rule acts.

## LEDs on PWM outputs (`led`)

User decision 2026-11-30.

* **What it drives**: a board `pwm-output` (software PWM, or the timer
  where the board file gives the output `pwm=`). On the wire:
  `kiseki/pwm/cfg` without a link, then `kiseki/pwm/set`. An output is a
  fan or an LED, never both (pin claim). The board files' own `led`
  resources (`STATUS`) are the firmware's status LEDs (refused). A plain
  GPIO `output` or a heater output as an LED, and more than four PWM
  outputs per device (`MAX_PWM_OUTPUTS`), are not built (K-117); a fan or
  LED on a board output with index 4 or above is a config error that lists
  the usable ones. `max-power 0` is a config error on an `led`, a `fan`
  and a `heater` alike.
* **Machine**: `Machine::set_led(name, 0..1)` (every state but Shutdown,
  Faulted included: a light is no hazard), `queue_led` (at print time,
  like a fan), `leds()`. G-code `SET_LED [LED=<name>]
  BRIGHTNESS=<0..1>`; CLI `led <name> <0..1>`. No rule ever changes an
  LED: job end, cancel and faults leave it alone.
* **States**: device reset or power-on: off (driven inactive like every
  PWM output); host connect: `default`; machine fault, device fault, host
  loss, session end: unchanged; panic, HardFault, tick-overrun and
  bootloader entry: forced inactive with the other PWM output pins.

## Addressable LEDs (`neopixel`)

User decision 2026-11-30.

**Split.** The host owns colours, colour order and the brightness cap:
it turns the chain's colours into frame bytes in wire order
(`round(value x max-brightness x 255)` per channel) and sends them. The
device stores and clocks out bytes; it knows nothing of colours.

**Wire** (`docs/protocol.md`): `kiseki/led/info` (0x38) reports the
chains the image drives, the frame buffer (`max_bytes`) and counters;
topic `kiseki/led/write` (0x6c) carries up to 32 bytes at an offset into
a *staging* buffer and, on the last chunk of a frame, `show = n`: the
first `n` staging bytes are copied into the *latched* frame in one step.
A frame is never torn by a later chunk or a lost one (the host resends
the whole frame on a failed send). A frame latched while another is on
the wire waits; a newer one replaces it (latest wins). Between frames the
line rests low for 500 µs (`kiseki_fw_support::neopixel::RESET_GAP_US`),
more than six times the longest datasheet reset time. A write outside the
buffer or to a chain the device lacks changes nothing and is counted
(`refused`).

**Frame buffer.** `kiseki_fw_core::MAX_LED_BYTES` = 256 bytes per frame
(85 RGB or 64 RGBW LEDs), one chain per device (`MAX_LED_CHAINS` = 1;
K-121). fw-core keeps two 256-byte buffers (staging, latched) in the
board's `LedPort`, which exists only in an image with the LED code
(`cfg(neopixel)`); the driver adds the waveform buffer (one byte per bit:
2 049 bytes). The config is checked against the device's reported
`max_bytes` at bring-up.

**Timing** (one waveform serves every part; `fw/kiseki-fw-support/src/neopixel.rs`):

| | T0H | T1H | T0L | T1L | period | reset |
|---|---|---|---|---|---|---|
| WS2812B (Worldsemi WS2812B datasheet, no revision mark, p. 3 "Data transfer time") | 0.40 µs ± 150 ns | 0.80 µs ± 150 ns | 0.85 µs ± 150 ns | 0.45 µs ± 150 ns | 1.25 µs ± 600 ns | above 50 µs |
| SK6812 (SPC/SK6812 Rev. 01, p. 5), SK6812RGBW (SPC/SK6812RGBW Rev. 01, p. 5, section 10) | 0.30 µs ± 150 ns | 0.60 µs ± 150 ns | 0.90 µs ± 150 ns | 0.60 µs ± 150 ns | 1.25 µs ± 600 ns | 80 µs |
| Kiseki target | 0.35 µs | 0.70 µs | 0.90 µs | 0.55 µs | 1.25 µs | 500 µs |

On the G0B1 (timer clock 64 MHz): 80 counts per bit, T0H 22 counts
(343.75 ns), T1H 45 counts (703.125 ns); inside every window of both
parts (`Timing::for_clock` refuses a clock whose rounding leaves one;
tests for the G0 and H723 timer clocks and a sweep of 3 to 300 MHz).

On the RP2040 (system clock 125 MHz, PIO clock divider 3): 52 cycles
of 24 ns per bit (1 248 ns), T0H 15 cycles (360 ns), T1H 29 cycles
(696 ns), inside every window of both parts (`Timing::for_pio`).

**Device driver (RP2040).** PIO1 state machine 0 makes the waveform from
the colour bytes themselves, DMA channel 0 feeds them to its FIFO, no
interrupt is enabled; thread mode copies the frame and starts the
channel. The motion interrupt never touches the chain. Details and the
forcing of the data line: [rp2040.md](rp2040.md) "RGB LED chain" and
"Safe states".

**Device driver (STM32G0B1).** The board's `neopixel ... timer=` output
(TIM1, TIM16 or TIM17: a main-output-enable timer with an update DMA
request) runs in PWM mode 1, one bit per period, compare preload on;
DMA1 channel 3 (DMAMUX channel 2, request `TIMx_UP`: RM0444 Rev 6
Table 55, p. 298) writes one compare byte per update event (byte to
word, zero-extended: RM0444 Table 51, p. 283), and a final 0 leaves the
line low. Thread mode encodes the frame and starts the channel; no
interrupt is enabled on the timer or the DMA channel, so the motion
interrupt is never preempted by the LED path. The data pin runs at
OSPEEDR "high" (edges at most 11 ns at 50 pF against a shortest high time
of 344 ns: DS13560 Rev 6 Table 58, p. 97). Bus cost: one DMA transfer per
bit (at most 2.56 ms per 256-byte frame), well under 10 % of the bus
cycles during a frame; a tick that overlaps a frame runs at most about
10 % longer (hwtest 183). The LED channel is "very high" priority, above
the eddy probe's I2C on DMA1 channels 1 and 2; a fan on hardware PWM and
the chain on the same timer is a build error.

*Pin states.* Boot: a GPIO output driven low until the timer runs with
compare 0, then moved to the timer, still low. Panic, HardFault,
unhandled exception and bootloader entry (`hal::force_safe_terminal`):
the DMA channel stops and the pin goes back to a low GPIO output (a frame
on the wire is cut short). The recoverable paths (tick overrun, a refused
tick, a motion stall, the lock-outs) call only `force_safe_levels`: the
chain keeps running. Machine fault, device fault, host loss, session end:
unchanged. An image without the LED code answers `kiseki/led/info` with
"unknown key".

**Families.** The driver is built only when the config declares a
`neopixel` on the device. G0B1: SKR Mini E3 V3.0 (PA8 = TIM1_CH1); EBB36
(PD3 = TIM1_CH2N; with a `neopixel` the image is above the 85 % budget,
`fw/README.md`). H723: no driver (K-120). Effects and animations: K-119.

**Current.** The datasheets give no supply current per LED in a table
(SK6812 / SK6812RGBW Rev. 01: 1 mA static IDD); each channel is a
constant-current output switched by the LED's own PWM (SK6812RGBW Rev. 01
section 8: FPWM 1.2 kHz), so the mean current scales with `max-brightness`.
Keep the strip's rated full-white current times `max-brightness` under
what the 5 V supply and the board header carry.

**Machine and G-code.** `Machine::set_neopixel(name, range, [r, g, b,
w])` (every state but Shutdown), `queue_neopixel`, `neopixels()`. G-code
`SET_LED [LED=<name>] [INDEX=<n>|RANGE=<a>-<b>] [RED=] [GREEN=] [BLUE=]
[WHITE=]` (LEDs counted from 1, colours 0..1, a colour not given is 0; no
INDEX/RANGE = every LED; `BRIGHTNESS=` is refused on a chain). `LED` may
be left out when the config has exactly one light of the kind the form
addresses. CLI `neopixel <name> <r> <g> <b> [<w>] [@<n>|@<a>-<b>]`. An
`led` and a `neopixel` may not share a name.

The simulated chain decodes the encoder's waveform against both
datasheets; it does not model the timer's preload by one period, the
final 0 word, the DMA request pending while the channel is disabled or
the end-of-frame detection. Those rest on RM0444.

## Sensor models

`kiseki_thermal::sensor`. Raw sum → per-conversion code `c = raw / 16`
→ ratio `v = (c + 0.5) / 4096` (mean code of an ideal ADC is `v·2^N -
1/2`) → `R = Rp · v / (1 - v) - Rseries` → curve. The pull-up and the ADC
reference are the same 3.3 V rail on the supported boards (SKR Mini E3
V3.0 schematic: 4.7 kΩ to 3.3 V, VREF+ tied to 3.3 V), so the reading is
ratiometric and needs no VREF calibration. The SKR's 2 × 2.37 kΩ between
the divider node and the ADC pin carry no DC current and are not a series
resistance; a board with a resistor inside the sensor leg declares
`series-ohm=` on its `thermistor`.

| `sensor-type` | model | source |
|---|---|---|
| `epcos-b57560g104f` | table −55..300 °C, 5 K steps, interpolated linearly in (ln R, 1/T) (exact for a beta curve between points) | EPCOS (TDK) data sheet "NTC G560/100k/+", B57560G104+, issue a, 25.09.01: R25 = 100 kΩ ± 1 %, B(0/100) = 4036 K ± 1 % |
| `semitec-104nt-4-r025h42g` | table −50..300 °C | SEMITEC NTC product catalog Cat. No. 129M, "NT Thermistor": R25 = 100 kΩ ± 3 %, B25/85 = 4267 K ± 2 % |
| `semitec-104nt-4-r025h43g` | table −50..300 °C | same catalog, B25/85 = 4390 K ± 2 % |
| `pt100`, `pt1000` | Callendar–Van Dusen, A = 3.9083e-3, B = −5.775e-7, C = −4.183e-12 (C below 0 °C), R0 = 100 Ω or 1000 Ω | IEC 60751 |
| `ntc-100k-3950` | beta, R25 = 100 kΩ, B = 3950 K | the generic part's name states these numbers; no datasheet; a config warning says the beta model is approximate at printing temperatures |
| `"beta" r25= beta=` | beta | user |
| `"steinhart-hart" a= b= c=` | Steinhart–Hart | user |
| `"points" { point T R; point T R; point T R }` | through three measured points (solved exactly): Steinhart–Hart when the resistance falls with temperature (NTC); when it rises (an RTD-like sensor, e.g. the Sovol Zero's hotend), `R = c0 + c1 t + c2 t²` (the Callendar–Van Dusen form above 0 °C), refused unless it rises and stays positive over −100..540 °C (the lowest `min-temp` to the highest `max-temp` plus the device's 40 °C range margin); points that do not change in one direction are refused; a Steinhart–Hart fit (from points or `"steinhart-hart"`) is refused unless it falls at every point and gives one temperature per resistance over the heater's `min-temp`..`max-temp` + 40 °C (a sensor's `min-temp`..`max-temp`): with `c` < 0 it turns over, and past the turning point a larger resistance reads hotter again (K-603) | user |

Not built in: Semitec 104GT-2 (its R/T table is not in the obtainable
catalog; no invented coefficients: use `"points"` with its datasheet
values). Tests check every table point, the catalog's own B values from
the tables (4267/4390 K ± 0.5 %, EPCOS 4036 K ± 4 K), PT1000 at 100 °C
(1385.055 Ω), 200 °C, −50 °C, round trips, and a Steinhart–Hart fit
through three EPCOS points within 0.5 °C of the table over 25..300 °C;
the rising fit through its points and round trips over −100..540 °C,
the PT1000 recovered from three of its points, and the refusal of points
that bend over inside the range (one turning over at 510 °C included).

**Above the highest point** a `"points"` curve is extrapolated. Config
validation warns (does not refuse) when `max-temp` is above the highest
point, for a heater or a `temperature-sensor`, so the readings up there
get checked against a reference. For the rising fit the error there is
dominated by the points themselves (a 1 °C error in the top point weighs
about 1.75 °C at 55 °C above it on the Sovol Zero's points), not by the
form: RTD-like networks through the same three points read within 1 °C
of the quadratic at 355 °C, the quadratic on the hot side.

**Uncertainty**: `Divider::resolution(t)` = °C per ADC code at `t`
(status prints it). EPCOS 100k on 4.7 kΩ: 0.13 °C/code at 200 °C, 0.68
at 290 °C. Config validation warns when it exceeds 1 °C at `max-temp`
(e.g. a Semitec 104NT-4 at 350 °C), and refuses a sensor that cannot
separate `min-temp` from `max-temp`. Tolerance of the part itself
(± 1..3 % R, ± 1..2 % B: several °C at 250 °C) comes on top.

**Raw limits** the machine sends (`machine::heater::device_config`):
`raw_hot` = raw(`max-temp`); valid range from raw(`min-temp`, default 0 °C)
to raw(`max-temp` + 40 °C), which config validation requires to be at
least one code hot-ward of raw(`max-temp`) (the device refuses the
heater otherwise); jump = 20 °C × the steepest |d raw/dT| over
the range; runaway rise = 2 °C × the flattest slope (so 2 °C anywhere is
at least that many units), at least one ADC code; runaway duty 90 % of
`max-power`; stuck reports = `stuck-time` × the device's reports per
second (4, fw-core `REPORT_HZ`), clamped to 1..`MAX_STUCK_REPORTS`.

## Device protocol

See `docs/protocol.md`, "Thermal": `kiseki/thermal/info` (0x28),
`kiseki/heater/cfg` (0x29), `kiseki/pwm/cfg` (0x2a), topics
`kiseki/thermal/report` (0x48), `kiseki/heater/set` (0x68),
`kiseki/pwm/set` (0x69). Configuration gate: heater commands refused
until configured; reconfiguration while active only if no limit is
weaker; configuration is RAM only (every reset starts unconfigured, the
machine configures at connect).

## Controllers

`kiseki_thermal::control::Controller` (`update(dt, temp, target, fan,
max_power) -> duty`), run once per report.

* **bang-bang** (`control "bang-bang" { hysteresis 2 }`): full `max-power`
  below `target - h`, off above `target + h`.
* **model** (`control "model" { gain; time-constant; dead-time; fan-loss;
  power-fall; fan "part"; response }`): lumped first-order model
  `dT/dt = (gain·u / d − (T − Tamb)(1 + fan_loss·f)) / τ`, where
  `d = 1 + power_fall·(T − Tamb) / 100` is 1 but for a PTC heater. Feed-forward = the
  hold duty for the target with the current fan; Smith predictor (the
  model runs ahead of the sensor by the dead time; measured minus delayed
  model corrects the estimate of the block temperature now); PI on the
  estimate tuned by internal model control (Kp = τ · d / (gain · response), `d` at the target).
  The integral (Ti = 4 · response, at most τ) adds up the error less what
  the block's own movement accounts for, so a climb at the pace asked for
  winds nothing up, while heat the model does not know (soaking into the
  metal around the block, filament) is made up for within a few times
  `response`. It stands still while the output is saturated. "Much better" means:
  full power until the predicted temperature approaches the target (fast
  heat-up), no overshoot from dead time or windup, a fan switching on is
  compensated by the feed-forward before an error builds up, and the same
  model drives the host's model-divergence safety rule.
* **pid** (`control "pid" { kp; ki; kd }`, `kiseki_thermal::pid`): the
  parallel form with a duty of 0..1, so `kp` is duty per °C, `ki` duty per
  °C and second, `kd` duty per °C/s. The derivative acts on the measured
  temperature through a first-order filter (an eighth of `kd / kp`, at
  least 1 s); the integral moves only while the output is not saturated or
  the error pulls it back, and stays within 0..`max-power`. It knows no
  fan, and the two rules that need a model (model divergence, hold duty)
  do not run: a sensor that reads low goes unnoticed, as with bang-bang.
  Ranges `kp` up to 2, `ki` up to 1, `kd` 0..100: gains written for a duty
  of 0..255 are refused. `kp` is at least 0.05 x `max-power`
  (`pid::MIN_KP`): the rules for a sensor off the block need 90 % duty,
  which the proportional part then asks for at an error of 18 °C. With a
  weaker `kp` a detached sensor heats the block unwatched at a partial
  duty. The gap that remains is a `kp` near the limit with a target less
  than 18 °C above the surroundings, a heated chamber included: at the
  limit with `kp / ki` of 3600 s, a simulated bed reaches 157 °C before
  the fault with a target of 35 °C, and 199 °C with 60 °C in a 50 °C
  chamber. Calibrated gains need an error of only 2 to 9 °C (that chamber:
  fault after 16 s, bed 64 °C). `kp / ki` is at most 3600 s and `kd / kp` at most 300 s, beyond
  which the heater holds far off its target.

On the simulated hotend (40 W, 15 J/K, 2 s sensor lag, 210 °C;
`kiseki-thermal/tests/control.rs`) the model controller with the true
parameters does not overshoot and holds within 0.1 °C, and stays within
about 2 °C overshoot with gain, τ and dead time off by ±30-50 %;
bang-bang ± 2 °C overshoots 4.1 °C and swings 6.4 °C. A part fan switched
on at hold moves the model controller 0.02 °C (3.3 °C without the fan term).
PID with its calibration's gains overshoots 0.1 °C and holds within
0.1 °C; the part fan moves it 0.6 °C.

## Filament heat

The model is calibrated without extrusion, and melting filament takes
heat: `FILAMENT_HEAT` = 2.4 mJ per mm³ and °C above ambient (2.2 to 2.5
for the common plastics), so 4 mm³/s at 225 °C is about 2 W. The host
reads the active extruder's commanded position every 100 ms, counts new
filament (a retraction of up to 10 mm and its return count nothing), and
turns the flow since the last report into the duty it takes from a heater
of `wattage` W (`melt_duty`). The two rules that use the model allow for
it:

* hold duty: the upper limit rises by the window's mean melt duty; the
  lower one stays;
* divergence: the model runs twice, with and without the melt duty. Too
  little rise is judged with whichever predicts less, too much without it.

So the filament's heat only ever widens a limit: commanded filament that
does not flow (a jam, a runout) faults nothing. The controller does not
use the flow.

The hold-duty rule leaves room, and filament widens it for as long as it
is commanded, so a sensor that drifts low can go without a fault. The
hottest block of the simulated 40 W hotend that never faults, at a reading
of 200 °C with `wattage` 50:

| filament | block |
|---|---|
| none | 273 °C |
| 10 mm³/s flowing | 242 °C |
| 18 mm³/s flowing | 228 °C |
| 18 mm³/s commanded, none flowing (a jam as well) | 364 °C |

Flowing filament needs its own heat, which leaves less for the block; the
last row takes two failures at once.

## Heat soak

The metal around a heater block (the heat break, a bed's frame and plate)
goes on taking up heat for minutes after the block is at its target. Until
it is warm, holding the target takes more duty than the steady state, up to
three times as much on a small hotend that heats in seconds; after a step
down it gives heat back, and the duty is lower. The model has no term for
it: its gain is the steady state. The two rules that use the model allow
for it with a settling time (`MonitorParams::settle`, 300 s for a hotend,
600 s for a bed; no config key). It starts when the reading first comes
within 15 °C of a target, and starts over when the target moves more than
15 °C from that one.

* Hold duty: its window (60 s, bed 120 s) begins when settling is over.
* Divergence: while settling, too little rise does not count for a reading
  within 15 °C of the target that has not fallen by 10 °C in the window. A
  sensor that comes off or a heater that fails shows as a falling reading,
  which leaves that range within seconds, so both are found as fast as
  without settling (`kiseki-thermal/tests/calibration.rs`). A window that
  was settling keeps the allowance if the target changes before it ends. A
  window that began above the target counts no too little rise, settling or
  not: the reading is on its way down.
* The allowance ends where the missing rise grows. The soak only dies away,
  so a window that misses 10 °C more of the model's prediction than the
  best one so far at that target is judged as if settled. That is a sensor
  **working loose**, whose reading the controller holds at the target. On
  simulated hotends at 235 °C, with a sensor losing contact over 4 minutes,
  the fault comes with the block at about 360 °C at most.

The price is a sensor that **reads low from the start**: it is found 6 to 7
minutes after the target is reached on a hotend, and 12 to 14 minutes on a
bed. Until then its block is as hot as the error makes it: 376 °C for a
reading 40 % low at 235 °C. One that starts to read low while a target is
held is found within two windows (2 and 4 minutes). A target that changes by
more than 15 °C more often than the settling time keeps the hold-duty rule
and the growth check from working: a sensor that comes loose slowly is then
not found. Smaller changes more often than the hold-duty window also keep
that rule off.

## Calibration (model identification)

`Machine::calibrate_heater(heater, target, fan)` / CLI
`ks heater calibrate <heater> <°C> [fan]`, run by
`kiseki_thermal::tune::ModelTune`:

1. A steady cold reading for 5 s: ± 0.5 °C, and not falling by more than
   0.2 °C. It is the ambient.
2. Full power to 60 % of the way to the target (about 135 to 150 °C for a
   hotend), then off for half that time (10 to 60 s). The fit
   (`kiseki_thermal::model::fit`) takes the rise rate `gain / τ` and the
   sensor's lag from this: for each candidate lag it regresses the rate of
   the temperature (over 4 s strides) on the duty seen through that
   first-order lag and `T − Tamb` by least squares; the smallest residual
   wins. The gain of so short a run is only good enough to hold with: heat
   that still soaks away looks like loss.
3. Hold, with the model controller on what is known so far (a smooth
   duty): that level; with a fan, that level with the fan at full, then
   without it again; and then the target. The fan comes up over 45 s and
   waits while the reading is 4 °C low. The fan is measured at the lower
   level because a sensor that works loose while it runs looks like fan
   loss, and the hold after it shows that before the heater is hot.
4. A hold lasts until the duty is steady. A window is the time in which
   full power would heat the heater by 20 °C, but 30 to 120 s. The mean
   duties of three windows in a row, less what the block itself stored and
   per °C above ambient, lie within 2 %, and either within 0.6 % or with
   the window 4 minutes earlier within 2 %. A hold that reaches its limit
   (30 windows, at most 30 min) with only the first of these is accepted
   with a note; otherwise it is an error. The hold after the fan only waits
   for the duty to come back.
5. `gain` = `(T − Tamb) / duty`, the geometric mean of the two holds
   without the fan; `fan-loss` from the duties at the lower level with and
   without it; `time-constant` = `gain` over the rise rate.

**What is left of the soak.** A slow decay looks steady. On simulated
heaters whose surroundings take up heat with time constants of 1 to 60
minutes (up to 6 J/K on a hotend, 400 J/K on a bed), the gain comes out at
most 13 % low. The worst is around 15 minutes, and carries no note. Neither
does a start 5 to 10 °C above the room (the gain up to 11 % low) or air that
the bed warms by 40 °C during the run (up to 27 % high). About 6 % of
healthy simulated hotends are refused, most with a sensor lag above about 9
s, and about 5 % of simulated beds, most as not steady.

**One gain for two temperatures.** The loss per °C grows with the
temperature (radiation, convection), which one gain cannot follow. The mean
of two temperatures halves the error. On simulated hotends whose loss per
°C grows by 14 % and by 18 % between 150 and 235 °C, the hold duty of the
model is within 10 % and 13 % of the true one at 150 °C and at a
target of 225 or 250 °C. The hold-duty rule warns only outside about ± 20 %,
so a second term in the model would buy nothing for a heater of constant
power.

**PTC heaters** (`ptc #true`). Their power falls as they warm, so the duty
per °C grows much faster than the loss. The model then has `power-fall`
`p`: at the same duty the power is `1 / (1 + p (T − Tamb) / 100)` of that at
ambient, and the duty per °C is a straight line in the temperature. The two
holds without the fan give the line, and with it `gain` (at ambient) and
`p`, which takes in the growth of the loss as well. `time-constant` and
`dead-time` come from a second fit of the climb with the duty scaled by the
power the heater had. The climb itself shows how much of `p` is power: the
share of it with the smallest residual is taken, because loss taken for
power would come out as sensor lag. The rise rate is matched at the lower
level. On simulated 64 W hotends whose power falls with `p` of 0.2 to 0.8,
calibrated at 210 or 260 °C, the hold duty of the model is within 3 % of the
true one from 150 to 260 °C and within 10 % at 350 °C. With a fall of 0.6 or
more some sound heaters are refused, most at a fall of 0.8 or a target
above 260 °C. A `gain` above 20000 or a `power-fall` above 10 is refused.

Nothing has shown how far the power falls when the target is first
approached, so the limits below are wider for such a heater: the heat check
lets the duty per °C grow by 30 % from the lower level to the target before
its 15 %, and the ratio of the two holds may be 1.6. A sensor that comes
loose after the first hold and still reads 60 % of the rise gets the block
to about 385 °C at most at a 285 °C target, 333 °C without `ptc`; the hottest
case at that target, a sensor reading 40 %, stays at 444 °C. At a 350 °C
target a sensor that comes loose late and still reads 60 % gets it to
475 °C, 409 °C without `ptc`; at 40 % it is 549 °C either way.
A smaller loss can end in a saved model, its error taken for `power-fall`:
simulated down to a sensor that reads 75 % of the rise (80 % without `ptc`),
whose block is then at 462 °C (435 °C) at a 350 °C target without a fault. The setting is the user's
to give because a PTC heater and a sensor working loose look the same in
the duty.

**What it refuses.** Nothing is saved when a hold does not settle; when a
reading falls 15 °C below its level (or below the highest of the climb);
when the duty of a hold rises 8 % (and 0.4 duty points) above the least it
has had, or is not back down after the fan; when, on the way to the target
and there, the heat put in runs ahead of the reading (below); when the loss
per °C at the target is not 0.9 to 1.4 x that at the lower level (a start
that was not cold, a draught; above about 1.25 the heat check refuses
first); when the fan at full saves more than 10 % of the duty; when holding
the target with the fan would take more than `max-power`; or when the
runaway rules, run with the new model on the calibration's own samples,
would have faulted. A fan loss under 3 % is taken as 0, with a note that the
fan made no difference. A heater that would warn on its own samples gets a
note, and so does a start that reads above 35 °C.

**Safety rules** stay active, in the device and on the host, except the two
that use a model: the model in force is the one being replaced, may be
wrong, and may know nothing of the fan. The falling reading, the rising duty
and, from the climb to the target on, the heat put in stand in for them: the
run ends when the heat put in, by the lower hold's gain, runs ahead of the
reading by 15 % of the target's rise above ambient plus what the lower hold
soaked up and the sensor's lag. What they cannot see is a sensor that is
**already loose when the first hold ends** (about five minutes in): nothing
tells it from a heater that needs more power, and the block gets as hot as
the error makes it, 375 °C for a sensor reading 60 % of the rise at a 235 °C
target and 560 °C for 40 %. One that is still coming loose after that ends
the run with the block at 365 °C at most at a 235 °C target and 445 °C at
285 °C (simulated, down to 40 %).

On the simulated heaters (`kiseki-thermal/tests/calibration.rs`; true
values in brackets):

| heater, target | time | gain | τ, s | fan-loss | overshoot |
|---|---|---|---|---|---|
| 40 W, 15 J/K hotend, 220 °C | 9 min | 597 (597) | 224 (224) | 0.50 (0.5) | none |
| 50 W, 5 J/K hotend that soaks up heat, 235 °C | 15 min | 1554 (1562) | 160 (156) | 1.09 (1.1) | 0.6 °C |
| the same with twice the soak | 22 min | 1540 (1562) | 159 (156) | 1.07 (1.1) | 0.6 °C |
| 220 W bed, 60 °C | 19 min | 184 (183) | 670 (667) | 0.05 (0.05) | none |
| the same, 100 °C | 23 min | 184 (183) | 669 (667) | 0.05 (0.05) | none |
| the same with 200 J/K of soak, 100 °C | 41 min | 178 (183) | 653 (667) | 0.03 (0.05) | none |

Roadmap: K-37.

## Calibration (PID)

`Machine::calibrate_heater_pid(heater, target)` / CLI
`ks heater calibrate <heater> <°C> --pid` / `heater.calibrate` with
`method: "pid"`: the relay method of Åström and Hägglund
(`kiseki_thermal::pid::RelayTune`). `max-power` below the target, off
above it (± 0.5 °C), makes the heater oscillate around the target; it may
start warm. The first cycle carries the overshoot of the climb and does
not count; the run ends when period and swing of the last three cycles
are each within 15 % of their mean. It fails after 15 cycles, when the
target is not crossed for an hour, when the readings carry noise of
more than about ± 0.5 °C (it would switch the relay) or come in steps of
about 1 °C, or when the gains are outside the limits of
`control "pid"`. All safety rules stay active. The
target is where the gains are measured: use the printing temperature. The
first overshoot, a few °C (15 °C with an 8 s sensor lag and a 60 °C
target), has to fit below `max-temp`.

Period `Pu` and swing give the ultimate gain `Ku = 4 d / (π a)`, `d` and
`a` half the duty's and the temperature's swing. Two rules turn them into
gains:

| rule | Kp | Ti | Td |
|---|---|---|---|
| Tyreus-Luyben (the result) | Ku / 2.2 | 2.2 Pu | Pu / 6.3 |
| Ziegler-Nichols (printed beside it) | 0.6 Ku | Pu / 2 | Pu / 8 |

A heater is one large lag, for which the short integral time of
Ziegler-Nichols overshoots. In the simulator
(`kiseki-thermal/tests/control.rs`), overshoot from cold and the dip when
the fan goes to full:

| heater, target | Tyreus-Luyben | Ziegler-Nichols |
|---|---|---|
| hotend 210 °C | 0.1 / 0.6 °C | 0.7 / 0.5 °C |
| hotend 210 °C, 8 s sensor lag | 0.0 / 1.0 °C | 2.0 / 0.7 °C |
| bed 60 °C | 0.1 / 0.0 °C | 0.6 / 0.0 °C |

The Tyreus-Luyben gains are saved. `heater.apply` / `ks heater apply
<heater> [--aggressive]` saves and uses either set of the heater's last
run. There is no config key for the rule: the config holds the gains.

## Where a calibration's result goes

A calibration of either kind saves its `control` node in the saved data
(`docs/config.md` "Saved data") and the heater runs with it when the call
returns, with target 0. One function builds the controller, the model of
the reads-low check and the model's fan, at bring-up and here
(`heater.rs`, `controller_of`), under the machine lock. The heater stays
reserved until then, so no command can set a target in between. The
monitor keeps its state: its limits do not come from the control.

* Before anything heats, the saved data is checked: it can be written, and
  the config loads with a control of this kind in it. Otherwise the
  calibration is refused.
* What goes in force is the control the config loads with the new text in
  the saved data, so the running heater and the next start agree, and the
  limits of the config apply to a measured value.
* A run that is aborted, halted or ended by a fault saves nothing and
  leaves the old control. Once the measurement is complete, a halt may
  come too late to stop the save: the result is then saved, with the
  heater off.
* However the run ends, the heater's target is 0, and a target queued
  before the end (an `M104` behind a dwell) is dropped when it comes due.
* If the save fails after the run, the answer carries the result, its
  config text and the reason (`Calibration::saved`), and the old control
  stays in force.

`Machine::config` is the config in force: as started, with the controls
and input shapers saved since. `Machine::save_heater_pid` is what
`heater.apply` calls: the heater must be off and no calibration running.

## Machine and G-code

* `set_temperature`, `wait_temperature(TempWait)` (hotend ± 2 °C for 3 s,
  timeout 10 min; the other kinds ± 1.5 °C for 5 s, 30 min; by the heater's `kind`), `temperatures`,
  `set_fan`, `fans`, `can_extrude` (`min-extrude-temp`, for the extruder
  work), `calibrate_heater`, `calibrate_heater_pid`, `tool_heater` (the toolhead's `heater`),
  `bed_heater`
  (the heater of kind `bed`). Heater commands work from Connected (motors released,
  "cold state"); refused while Faulted.
* `turn_off_heaters`: every heater target 0 and zero duty sent at once,
  on every heater whose link has not failed, even after an earlier send
  failed (the same pass as a fault's heaters-off, `Peripherals::all_off_checked`);
  the heaters whose zero duty was not sent are the error. Fans untouched.
  It advances the thermal off generation: a target queued before it
  (`queue_temperature`, M104/M140 in a stream) is dropped when its print
  time comes, so an earlier line cannot reheat; a later set heats again.
  Every heaters-off (faults, shutdown, aborted heat waits) advances it too.
* The daemon's `heater.off_all` is `turn_off_heaters` run by the command
  queue in order, taken only while the printer is idle: a convenience, not
  a safety stop ([decisions](decisions.md) "Safety: heaters";
  [`docs/dev/09-host.md`](dev/09-host.md), "Typed methods for the panels").
* `wait_temperature_range(TemperatureSource, minimum, maximum, timeout)`
  and its nonblocking form `begin_temperature_range` /
  `poll_temperature_range`: a read-only wait for one source (a standalone
  `temperature-sensor`, or a heater's own thermistor whatever its target)
  to read inside a closed range, after the work queued before it has run
  (`begin_drain`/`poll_drain`). Only a finite reading from a report at
  most 1 s old (host time, stamped as each report is processed) counts; a
  diagnosed sensor fault, a machine fault or stop, a lost source device
  or a pending thermal alarm ends it with an error. An abort ends it as
  it ends a heat wait (every heater off, an error, no fault); the wait
  consumes the abort flag and the stop the abort caused in the motion it
  was draining, so no later command inherits either. Under a front end's
  abort hold (the daemon, `Machine::hold_abort`, K-142) the flag is not
  cleared by the wait: it stays raised, so later operations of the same
  command end at once, and is consumed when the command ends. Timeout at most
  30 min.
* G-code: M104/M109 (S waits only when heating, R either way), M140/M190,
  M105, M106 S0-255 [P], M107, and the builtins `SET_HEATER_TEMPERATURE`,
  `TEMPERATURE_WAIT` (the range wait above, fixed 30-min deadline that
  also runs while a job is paused) and `TURN_OFF_HEATERS`: user guide
  page 7, "Named heaters, range waits, all off". A job shows a range wait
  as `waiting for sensor <name>` / `waiting for heater <name>`, an
  M109/M190 as `heating <name>` (`JobStatus.waiting`).
* CLI: `temps`, `heat <h> <°C>`, `wait <h>`, `fan <f> <0..1>`,
  `calibrate <h> <°C> [fan]`.

### Host thread health and queue safety

* No heater duty without live supervising threads: `Peripherals::process`
  checks `health::Health` before controlling; the motion or service
  thread having ended (an exit guard), or the service thread's heartbeat
  (every 20 ms) older than 1 s, is an alarm: duty 0 to every heater and a
  machine fault. The motion thread is either parked on its queue, waiting
  for the machine lock or holding it; one stuck holding the lock blocks
  every other sender and the device deadline (2 s) turns the heaters off.
* A panic in the motion thread (planning, streaming, a print-time action),
  the service thread or a periodic task is caught (`health::catch`) and
  becomes a machine fault: heaters off first, devices halted, queue
  dropped; `wait_idle`/M400, M109/M190 and queue calls return the error.
* Host no-progress watchdog: motion in the window that no run streams (no
  dwell waiting), or a run whose print time is 10 s past its committed
  end, for 10 s → fault. M109/M190 wait with the queue idle and a G4 is a
  dwell, so neither counts. Device-side cross-check: K-50.
* A heater the device reports disarmed while the host drives it (target or
  calibration duty > 0) is an alarm at the next report (2 reports of grace
  after a re-arm), not at the "not heating" rule.
* Abort during M109/M190 ends the wait and turns every heater off (targets
  0); the machine stays Ready (not a fault). A job cancel during a heat
  wait ends the same way. A wait timeout turns that heater off (user,
  2026-11-27).
* Cold extrusion at commit time: a move that feeds filament (E increases)
  is checked again when committed (≤ 250 ms before it runs): reading below
  `min-extrude-temp`, or a target lowered from at least it to below it
  (M104 S0 reaching its print time, or an all-off — `TURN_OFF_HEATERS`,
  a fault, a shutdown — clearing a hot target), is a **machine fault**
  (`cold extrusion while printing: …`): heaters off, devices halted, queue
  dropped, homing lost, `recover` needed; a running job ends Failed
  (user, 2026-11-27). The queue-time refusal before any motion
  stays a plain error. A new hotend target at or above the minimum
  (`M104`/`M109`, at once, or queued when no motion is ahead of the
  move) clears a lowered target; that is how to extrude again. Long
  extruding moves are queued in pieces of at most 1 s, so the check
  repeats at least every second. Tests:
  `crates/kiseki-gcode/tests/integration/safety.rs`.
* Cold extrusion at queue time (K-406): a move is refused when queued
  (`extrusion refused: …`, a plain error, nothing moves, the machine stays
  Ready; a file job ends Failed at that line) when the reading is below
  `min-extrude-temp`, and, for a move that feeds filament, when the target
  is lowered as above **and no queued target of that heater is still in
  the queue** (the rule is "the target in force when the move runs"). With
  one pending, the move is left to the commit-time check, which judges the
  target up to the commit horizon (about 250 ms) before the move runs: a
  raise queued behind running motion is not seen yet and the move faults
  (use `M109`). Retractions only need the reading (end G-code retracts
  after `M104 S0`). Each queued target holds a counter token
  (`heater::QueuedTargets`) that drops when its action runs or is dropped
  with the queue; an all-off does not drop the queue, so it gives each
  heater a fresh counter and targets queued before it no longer count.
* Console heater changes during a daemon job: `M104`/`M140`/`M106`/`M107` from the console act
  at once through `set_temperature`/`set_fan` (the same checks as an idle
  console); while the job prints, a target below the extrusion minimum
  for the extruder's heater is refused, so the console cannot cause the
  cold-extrusion fault above; while paused it is allowed and the rules
  above apply on resume.

## Simulator

`kiseki_sim::SimThermal`: per heater a two-node plant (block, sensor lag),
ADC codes through the same divider maths the host inverts plus seeded
uniform noise (± 1 code default), fans cooling plants (a `part` fan cools
the plants of `hotend` heaters; a model's named fan its heater). Fault injection:
`channel_fault` (open, short, stalled ADC), `plants[i].detached`,
`stuck_on`, `disconnected`, `fan_failed`; `power_cut` records the
cut-off hook (models a bound PS-ON relay). Default plants:
`PlantParams::hotend()` for a heater of kind `hotend`, `bed()` for the
other kinds. A plant can also have metal around the block that soaks up
heat and a loss that grows with the temperature (`fast_hotend()` has the
first). Every
simulated device gets the plants of the heaters on its board, including
a CAN toolhead on the simulated bus found by discovery (`--sim`): the
CoreXY example heats its hotend on the `tool` device that way.

## STM32 firmware

`adc.rs`: a thread-mode task converts every thermistor pin on ADC1 once
per millisecond (`blocking_read`, 160.5-cycle sample time, about 11 µs per
conversion: a short busy wait in the task, preempted by the motion
interrupt, never inside it), calibrated by `Adc::new` (ADCAL); results go
to sequence-numbered atomics that the motion interrupt reads through
`Thermal::adc_read` (a stale value counts as missing). Heater and fan
pins, held inactive from right after init, are switched by fw-core's PWM
through `Thermal::set_heater` / `set_fan`; nothing drives them until a
heater is configured and commanded. The panic handler and the Katapult
reboot path force the same pins inactive.

On the H723 the thermistor ADC is chosen at build time from the board's
pins (`kiseki_fw_support::chip::h7_thermistor_adc`): ADC3 (12 bit) for the
Octopus's port F pins, ADC1 (16 bit, reported as 12) for the Manta M8P
V2.0's ADC12_INPx pins; a board with thermistors on both is refused by
the build. Both run one software-started conversion at a time through
`kiseki_fw_support::adc_seq` (`chip/h7.rs`, `chip/h7/adc1.rs`). Anything
that is not a fresh, complete conversion of the requested channel gives
no value: a bring-up step that does not complete, an ADC1 configuration
that does not read back (CR, CCR, CFGR, CFGR2, DIFSEL, SMPR, PCSEL), ADC1
linearity-calibration bits (CR LINCALRDYW1..6) not all set after enable
(the enable is a read-modify-write that never toggles them, RM0468 Rev 3
28.4.8, p. 989), a conversion timeout, an overrun, a channel read-back
mismatch, an ADC1 data value wider than 16 bits. The conversion failures,
the width one included, count towards the out-of-service latch (16 in a
row, logged). The channel's published sample then stays
old and the stale rule above reports `SensorStale` and turns the heaters
off; it is never turned into a plausible temperature. An open or shorted
thermistor is a valid conversion (full scale or zero) and is caught by
the range check (`SensorRange`). ADC1 on the Manta: hwtest 272.

## RP2040 firmware

`kiseki-fw-rp` (the SKR Pico, [rp2040.md](rp2040.md) "Heaters, fans,
thermistors, inputs") runs the same fw-core thermal code, so every
device row of the safety argument above holds unchanged; a pulled USB
cable reaches `host_link_lost` through the USB suspend it causes (row
below). The ADC task is
the STM32's `adc.rs` (one-shot conversions on the RP2040's ADC, a
failed conversion gives no value and becomes `SensorStale`). The
firmware rows become:

| hazard | RP2040 mechanism | bound |
|---|---|---|
| boot, reset | heater and fan gates are SIO outputs driven low by the boot code's first instructions (`__pre_init`), before the image copy; held by the pad pull-downs and the board's gate pull-downs from reset to there and again during `embassy_rp::init` (milliseconds) | reset to `__pre_init`: the second stage plus a few µs (hwtest 429) |
| panic, HardFault, unhandled exception (on either core), bootloader entry | the terminal force: every gate's pad override (OUTOVER low, OEOVER enable) holds it low whatever its function select (SIO or PWM) and whatever the other core still writes, until a reset; core 0 then holds core 1 in reset, core 1 leaves a stop note that ends the watchdog feeding; then the watchdog resets (or the ROM's reset) | at once; after a fault the watchdog's reset 450 to 500 ms later (its last feed came 0 to 50 ms before; `docs/rp2040.md` "Two cores"); after the bootloader entry the ROM's reset |
| lock-outs, stall layer 2, tick overrun | the recoverable force: SIO clears for the heaters and software-PWM fans, compare 0 on every hardware-PWM fan's slice (SIO does not reach a pin on the PWM function); repeated every motion tick after a trip, every supervisor period while stalled | heaters at once; hardware-PWM fans from the slice's next wrap (one PWM period: 10 ms at 100 Hz, 100 ms at 10 Hz) |
| motion interrupt dead (core 1 hung), executor dead (core 0 hung) | the watchdog (fed by core 0's supervisor only while core 1's tick count moves and no core left a stop note) and the two stall layers, as on the STM32; a hung core 0 leaves the tick and fw-core's own watches running | core 1 hung: forced 100-150 ms, reset 500-550 ms; core 0 hung: `SupervisorLost` 250-350 ms, reset 450-500 ms (after the hang; `docs/rp2040.md` "Two cores") |
| watchdog reset leaves pins driven | PSM WDSEL read back at boot; a watchdog that would not reset the pads is a boot lock-out | – |
| no watchdog (`watchdog "off"`) | fw-core refuses `heater/cfg` unless `heat-without-watchdog "1"` and the printer config agree; build warnings | never heats |
| USB cable pulled, board on VIN | embassy-rp has no VBUS detection (it forces VBUS present), so the idle bus reads as a USB suspend; the link's suspend callback ends the session: `host_link_lost` turns the heaters off by SIO clears, halts motion and disarms the stop groups; the host-loss timeout (5 s) releases the drivers. The command deadline (≤ 2.25 s) stays behind it; a thread mode stuck longer than the executor-dead row's bound is that row's case | about 5 ms after the pull: 3 ms of idle bus before the controller reports the suspend (USB 2.0, 7.1.7.6; the last start-of-frame came at most 1 ms before the pull and the idle time counts from it) plus thread mode's latency to the receive loop (the USB task's callback wakes it in the same task: microseconds, at most 2 ms while a session end's settle runs), then the heater clears are the first writes of `host_link_lost`. From analysis. A cable pulled during a USB control transfer (a millisecond or two) is seen only at the command deadline (≤ 2.25 s). A thread mode stuck longer is the executor-dead row (≤ 350 ms); the command deadline (≤ 2.25 s) stays behind both |

Heaters are on software PWM through SIO, every write one store to
`GPIO_OUT_SET`/`GPIO_OUT_CLR`; the HAL's link half drives them only off.
The motion half lives in the motion state pinned to core 1, so only the
motion tick on core 1 can turn a heater on; core 0 (thread mode, its
interrupts) holds only the link half ([rp2040.md](rp2040.md) "Two
cores").
Fans on a PWM slice keep their duty while the chip hangs with the motion
interrupt dead (the slice runs on its own) until the watchdog resets the
chip, which resets the PWM block; as on the STM32 timers, faults and
host loss turn heaters off, not fans.
