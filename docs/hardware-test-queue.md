# Hardware test queue

Everything built for real hardware that has **not run on hardware yet**, as an
ordered checklist. Work top to bottom: later tests assume the earlier ones
passed. When a test passes, tick it, write the observed numbers into the bean
it names, and tick the bean's matching "hardware check" line. When a test
fails, open a bug bean and link it here.

Board: BTT SKR Mini E3 V3.0 (STM32G0B1) in the Ender 3, firmware
`fw/kiseki-fw-stm32` (see `fw/README.md` for building and flashing).

**Since 2026-11-27 every board file assumes Katapult** (user decision):
the default image is a `katapult` build (IWDG off, so it does not heat
until #45 passes). A test written for the stock SD-card bootloader (SD
card flashing, `NotSupported` in #46 (c)) needs `--config-node 'bootloader "sd-card" offset=0x2000'`
on the build.

## Common setup

From the repository root unless noted. Firmware images are built with
`cargo build-fw` (`docs/user/02-building-firmware.md`): `<board> --board`
plus the option flags, `--set key=value` for bench options, `--features` for
cargo features, and `CARGO_TARGET_DIR=<dir>` in front for a separate
directory (relative to `fw/`, as before). The direct builds with `KISEKI_*`
variables in `fw/` still work and give the same images; this file keeps them
only where the tool has no equivalent (`cargo run` under the debug probe, a
cargo profile override).

**A test that runs `kiseki-cli --config configs/printers/<x>.kdl ...` (bring-up
from a config) needs an image built for that config**: `cargo build-fw
configs/printers/<x>.kdl --device <name>`. The build hash an image reports folds
in the firmware options (`docs/firmware-build-proposal.md` section 6), so a
generic-board image (`<board> --board ...`, the default image) is refused by the
config's bring-up with `ERROR: device ... runs firmware that was not built for
this config ...` (hardware test 223). Tests that talk to the board without a
config (`--serial`, `--can`, `devices`) take any image. Where an entry below
says "the default image" and then runs a config, build the config's image
instead (the hardware session of 2026-11-30 ran before this check existed).

The image of a config is the image of its options, not of the printer: the three
Ender 3 configs derive different options (`ender3-skr-mini.kdl`: eddy probe on
EXP1.4/EXP1.5 at 400 kHz with external pull-ups and the LED driver;
`ender3-hwtest.kdl`: no eddy probe and no LED driver; `ender3-eddy-hwtest.kdl`:
EXP1.8/EXP1.6 at 100 kHz on the internal pull-ups, no LED driver), and a Trident
has one image per device. **Switching between configs on the same board needs a
reflash** with the other config's image. The image now on the bench board predates
the build-option check (it reports only the board and link): the first
`--config` bring-up with it is refused ("predates build-option checking"); build
and flash the config's image once with `cargo build-fw`. Cargo features
(`bench-stream`, `tick-profile`, `panic-test`, `watchdog-test`, ...) are part of
the hash too, so a config always refuses a test or bench image.

**Escape hatch for tests that deliberately run a config against another image**
(a test or bench image, or an image built for other options, as test 91 does to
reach the device-side `Bus` refusal): `kiseki-cli --config ... --allow-firmware-mismatch
...` (CLI only; not the daemon, not the API, not the config). A hash mismatch is
then a `WARNING: device ... runs firmware that was NOT built for this config`
line naming both hashes and bring-up goes on; every other check (schema, id,
previous-id, link kind, the device's own refusals) stays. The entries below say
where it is used. Without it a mismatch is the refusal of #223.

```sh
# Firmware (default board file). Add --config-node 'firmware { spare-pins "IO.1" }' for tests 11
# and 12 (exposes header I/O pin 1 = PD5 as pin 0; the default image has no
# host pins: the status LED belongs to the firmware).
cargo build-fw btt-skr-mini-e3-v3.0 --board
# Host tools and the schema file `call` needs:
cargo build -p kiseki-cli
cargo run -p kiseki-proto --features std --bin kiseki-schema-dump   # writes schema-out/
CLI=target/debug/kiseki-cli
DEV=$(ls /dev/serial/by-id/usb-Kiseki_Kiseki_device_*-if00)
```

Equipment: debug probe (SWD), logic analyser (>= 24 MS/s, 3.3 V logic),
micro-USB data cable. A scope is optional. A motor and 12/24 V supply only for
tests 15 and 27-31 (motor supply only, no motor, for 27, 29, 30).

The defmt log (`cargo run --release` in `fw/`, or `probe-rs attach ...`) is
needed for tests 1, 9 and 13. Without a probe, skip the log checks.

**Configuration before use (protocol 8).** The firmware refuses to enable
or stream a motor until its TMC2209 is configured: every test that enables
or streams a motor first runs, once per firmware boot and motor,

```sh
$CLI --serial $DEV driver setup <motor> --current 0.6
```

which needs the **12/24 V motor supply on** (the drivers' logic runs from
it; no motor needs to be connected). On USB power alone `driver setup`
fails with `NoReply` and enable/stream fail with "driver not configured"
(test 28). So tests 13, 14, 22, 23-24 and every `stream`/`move` need VM.

> **HAZARD: motors stay energised for 5 s after the host goes quiet.**
> Since protocol 9 the device releases every driver once it has heard
> nothing from a host for its host-loss timeout (default 5 s at every
> boot): after `kiseki-cli` exits, an enabled motor is released about 5 s
> later, and a USB unplug or port close stops motion at once and releases
> 5 s later (tests 40-42 check this). Between two `kiseki-cli` invocations
> a motor therefore holds only if the next one starts within 5 s. A test
> that needs it to hold longer runs `$CLI --serial $DEV host-timeout off`
> first (RAM only; a reset restores 5 s), and then the old rule applies:
> the motor stays energised until `motor disable`, a reset or a `Shutdown`
> fault. End every test that enables a motor with
> `$CLI --serial $DEV motor disable <motor>`, and keep a hand near the
> power switch.

---

## 1. Boot through the bootloader, status LED at 1 Hz

- [ ] **Closes:** blt-s6xx ("Flashes and boots via debug probe").
- **Equipment:** debug probe (or SD card for the no-probe path).
- **Do:** `cd fw && cargo run --release` (probe), or the SD-card steps in
  `fw/README.md`. Power-cycle once afterwards so the stock bootloader runs
  first and jumps to `0x0800_2000`.
- **Observe:** red Status LED D16; defmt log.
- **Expected:** LED 0.5 s on / 0.5 s off. Log starts with
  `kiseki-fw-stm32 0.1.0 on btt-skr-mini-e3-v3.0 (STM32G0B1RE), board hash ...`,
  `app at 0x08002000 (bootloader sd-card) ...`,
  `device tick 8000000 Hz on TIM2 (timer clock 64000000 Hz)`,
  `held inactive ["HB", "HE0", "FAN0", "FAN1", "FAN2"], hi-Z ["PS-ON"], inputs ["X-STOP", "Y-STOP", "Z-STOP", "E0-STOP", "PWR-DET", "SD-DET"]`,
  `motors ["X", "Y", "Z", "E"], pins [] ([]), motion tick 20000 Hz (400 device ticks), max 500000 steps/s per motor`
  (`pins ["IO.1"] (["PD5"])` in an image built with `--config-node 'firmware { spare-pins "IO.1" }'`),
  and `reset cause ResetCause { power: true, ... }, watchdog IWDG 500 ms`.
  No panic. After a power cycle (no probe attached) the LED still blinks.

## 2. Chip marking and bootloader offset

- [ ] **Closes:** board-file UNVERIFIED notes (mcu, flash-kib); report in blt-s6xx.
- **Equipment:** magnifier or phone camera; debug probe.
- **Do:** read the marking on U1. Then
  `probe-rs info` and, to see what is at the start of flash,
  `probe-rs read --chip STM32G0B1RE b32 0x08000000 8`.
- **Expected:** marking `STM32G0B1RET6` (512 KiB) or `STM32G0B1RCT6`
  (256 KiB). The first words are a vector table (initial SP `0x2000xxxx`,
  reset vector `0x0800xxxx` below `0x08002000`), i.e. a bootloader occupies the
  first 8 KiB. If it is RCT6, rebuild with `--config-node 'flash-kib 256'` and fix the
  board file (`mcu "STM32G0B1RC"`, `flash-kib 256`). If the board has Katapult
  instead of the stock SD-card bootloader, note its offset (blt-0fv4).

## 3. USB enumeration and device name

- [ ] **Closes:** blt-afx2 (part of "identify works on hardware").
- **Equipment:** USB data cable.
- **Do:** plug in; `dmesg | tail`; `lsusb | grep 1209:0001`;
  `ls -l /dev/serial/by-id/`.
- **Expected:** `cdc_acm ...: ttyACM0: USB ACM device`; `ID 1209:0001`;
  `usb-Kiseki_Kiseki_device_<device id>-if00 -> ../../ttyACM0`. The device
  id (12 base-32 characters from the UID, or the `id=` of a `--config-node 'link "usb" id=...'`) equals the
  `device id` in the boot log (see test 44). Log shows `USB configured`.

## 4. USB clock stability (HSI48 + CRS)

- [ ] **Closes:** decision "STM32G0 USB clock: HSI48 trimmed by CRS" (not
  verified on hardware); report in blt-afx2.
- **Equipment:** none (scope optional).
- **Do:** `dmesg -w` in one terminal; in another, run
  `for i in $(seq 120); do $CLI --serial $DEV clock || break; sleep 5; done`
  (10 minutes). Repeat once with the board on a hub and once on a direct port.
- **Expected:** no USB resets, `device descriptor read error` or
  disconnects in `dmesg`; every `clock` run succeeds.

## 5. Identify

**Image:** the config's image, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** identify answers: protocol 12, schema and board hash accepted (board hash bb5bd11e8919b447), link Usb, tick 8 MHz, motion tick 400, order 3, motors 4. This entry is OUT OF DATE: the device now reports `queue_depth: 64` (not 32), `inputs: 23` (not 6, every header pin is an input), `groups: 2`, `max_steps_per_tick: 25`.

- [ ] **Closes:** blt-afx2 ("kiseki-cli identify ... work on hardware").
- **Do:** `$CLI --serial $DEV identify`; compare with
  `cargo run -p kiseki-cli -- board check configs/boards/btt-skr-mini-e3-v3.0.board.kdl`.
- **Expected:** schema hash accepted (no mismatch error), `protocol_version`
  equal to the host's, `board_hash` equal to `board check`'s, `link: Usb`, and
  caps `tick_rate_hz: 8000000`, `motion_tick_ticks: 400`,
  `max_segment_order: 3`, `motors: 4`, `queue_depth: 32`, `pins: 0` (1 with
  `--config-node 'firmware { spare-pins "IO.1" }'`), `pin_schedule_depth: 8`, `sensors: 0`, `inputs: 6`, `groups:` fw-core's
  `MAX_GROUPS`,
  `max_message: 512`.

## 6. Call by name

- [ ] **Closes:** blt-afx2 ("call-by-name work on hardware").
- **Do:** `$CLI --serial $DEV call kiseki/clock` and
  `$CLI --serial $DEV call kiseki/motion/pos '{"motor":0}'` and
  `$CLI --serial $DEV call kiseki/motion/pos '{"motor":4}'`.
- **Expected:** `{"tick":<n>}`; an `Ok` position report for motor 0 with
  `position` 0 and `moving: false`; `{"Err":"NoSuchMotor"}` for motor 4.

## 7. Clock sync: rate and residual

**Image:** the config's image, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** five default `clock` runs: -41.39, -0.48, -5.75, -0.55, -16.04 ppm, max residual 7070, 679, 1918, 1569, 6845 ticks: |ppm| < 100 passes, but the runs do not agree within a few ppm and the residuals exceed "a few hundred" (FAILED as written). `clock --seconds 5` x3: -15.14, +10.24, -4.96 ppm, residual 374/226/245 ticks. Bean ksk-l02j.

- [ ] **Closes:** blt-wqu8 ("Results in design doc").
- **Do:** `$CLI --serial $DEV clock`, five times.
- **Expected:** `rate 8000xxx.x Hz (+N.NN ppm)` with |ppm| below ~100 (the
  8 MHz crystal's tolerance), the five values agreeing within a few ppm;
  max residual a few hundred ticks or less. Record all five lines in blt-wqu8.

## 8. TIM2 tick rate against the host over a long interval

- [ ] **Closes:** blt-wqu8 (rate plausibility).
- **Do:** `$CLI --serial $DEV call kiseki/clock; date +%s.%N`, wait 10
  minutes, repeat. Rate = delta ticks / delta seconds (add 2^32 if the tick
  wrapped; it wraps every 537 s, so wait less than that or count wraps).
- **Expected:** within ~100 ppm of 8 000 000 and consistent with test 7's ppm
  (the USB round trip adds about 1 ms of uncertainty to each reading, i.e.
  ~2 ppm over 10 minutes).

## 9. Reconnect behaviour

- [ ] **Closes:** blt-afx2 (session handling: `new_session` on DTR change and
  on USB disconnect).
- **Do:** (a) run `identify` twice in a row (port reopened); (b) unplug USB
  for 5 s, replug (board powered from 12/24 V so it keeps running), run
  `identify` and `clock`; (c) with USB power only, unplug/replug (reboot) and
  run `identify`.
- **Expected:** every command succeeds on the first try; no stale reply from
  a previous session. Log shows `USB disconnected` / `USB configured` for (b).
  For (b) the device clock keeps counting (no reset: `clock` tick keeps
  growing), for (c) it restarts near 0.

## 10. Motion interrupt is alive; idle tick cost

- [ ] **Closes:** blt-dram ("ISR time measured on the G0").
- **Equipment:** debug probe (defmt log).
- **Do:** leave the board idle for 30 s with the log attached.
- **Expected:** every 10 s
  `motion tick cost max N typical T device ticks (period 400)`. N is the
  longest SysTick body in 125 ns ticks, T the running mean. Measured on
  2026-11-28 before ksk-2823 (main e560642, SWD at a reduced tick rate):
  max 443, i.e. the idle tick took longer than its period and USB never
  came up (ksk-sta8). After ksk-2823 (idle early-outs, flash prefetch):
  unmeasured; #148 measures it. Anything near 400 means the tick overruns
  (and the guard trips, #149).

## 11. Scheduled pin toggles: scheduled vs actual edge times

- [ ] **Closes:** blt-8ygf ("Logic analyser capture").
- **Equipment:** logic analyser on header IO pin 1 (PD5) and GND; firmware
  built with `--config-node 'firmware { spare-pins "IO.1" }'` (pin index 0; `identify` shows
  `pins: 1`). The status LED is not a host pin any more.
- **Do:** start a capture (>= 10 s, >= 24 MS/s), then schedule 8 toggles
  3 s ahead, spaced 80 123 device ticks (10.015 375 ms; deliberately not a
  multiple of the 400-tick motion tick, so the phase walks):

  ```sh
  T=$($CLI --serial $DEV call kiseki/clock | tr -dc 0-9)
  for k in 0 1 2 3 4 5 6 7; do
    $CLI --serial $DEV call kiseki/pin/toggle \
      "{\"pin\":0,\"tick\":$(( (T + 24000000 + k * 80123) % 4294967296 ))}"
  done
  $CLI --serial $DEV clock      # rate/ppm to convert ticks to seconds
  ```

  Each call must print `{"Ok":null}`; `InPast` means the calls took longer
  than 3 s (raise 24000000). A ninth call before they fire gives
  `ScheduleFull` (8 slots).
- **Observe:** the 8 edges; the 7 intervals between them.
- **Expected:** 8 edges, alternating. An edge fires at the first motion tick
  at or after its scheduled tick (toggles run from the 20 kHz motion
  interrupt, not a compare channel), so each edge is 0..one motion tick late (0..100 us on a G0 burst image, 50 us H723) plus
  interrupt latency, and each interval is 10.015 375 ms x (1 + ppm/1e6)
  within about +-55 us. That misses the 25 us placeholder target by design;
  the fix is bean blt-ek1u. Record the 7 intervals in blt-8ygf.

## 12. Status LED patterns; the LED is not a host pin

- [ ] **Closes:** ksk-b1jt (user decision "status LED stays with the
  firmware"; PROPOSED patterns, docs/decisions.md and `fw/README.md`).
- **Equipment:** eyes, or a logic analyser on the LED's resistor (PD8) and
  on PD5; image built with `--config-node 'firmware { spare-pins "IO.1" }'`.
- **Do and expected:**
  1. Board powered, port closed: **slow blink** 500 ms on / 500 ms off.
  2. `$CLI --serial $DEV host-timeout 30` then, within 30 s, keep the port
     open with traffic (`$CLI --serial $DEV clock` in a loop, or a
     `machine` session): **heartbeat**, two 100 ms flashes per second. With
     the port closed again: back to the slow blink.
  3. Latch a fault (e.g. test 14's step-burst limit, or enable a motor and
     let the host-loss timeout expire): **fast blink** 100/100 ms until
     `clear-fault`.
  4. `$CLI --serial $DEV call kiseki/pin/toggle '{"pin":0,"tick":<3 s ahead>}'`
     toggles PD5 (analyser), the LED pattern is unaffected; `"pin":1` gives
     `{"Err":"NoSuchPin"}`. A default image (no spare pins) answers
     `NoSuchPin` for pin 0 and reports `pins: 0`.
  5. Panic (`panic-test`, test 22): LED **steady on** for ~0.5 s, then the
     watchdog reset restarts the slow blink.

## 13. STEP/DIR/ENABLE signals without a motor

- [ ] **Closes:** blt-2twi ("Step timing captured on logic analyser"),
  blt-dram (tick cost under motion).
- **Equipment:** logic analyser (>= 24 MS/s) on X STEP PB13, X DIR PB12,
  X ENABLE PB14 (probe the 100 R resistor-network pads on the MCU side, or the
  TMC2209 pins), GND. USB power only; no motor, no 12/24 V.
- **Do:** 12/24 V on (needed for `driver setup`, see common setup; still no
  motor). `$CLI --serial $DEV driver setup 0 --current 0.6`, start a
  capture (>= 5 s), then `$CLI --serial $DEV stream` (streams 200 segments
  on motor 0 = X and checks the position bit-exactly), then
  `$CLI --serial $DEV motor disable 0`.
- **Observe:** pulse widths, DIR-to-STEP setup, ENABLE level over time, total
  pulse count; with the probe, the `motion tick max cost` log line during the
  stream.
- **Expected:**
  - `stream` prints `streamed 201 segments, N checks, final position P (bit-exact)`.
  - ENABLE (active low) goes low when `stream` enables motor 0
    (`kiseki/motor/enable`, protocol 7), about 130 ms (`ENABLE_SETTLE`)
    before the first STEP, and **stays low** after the stream ends (explicit
    enable; release it with `$CLI --serial $DEV motor disable 0`, then it
    goes high).
  - Rising STEP edges = whole-step change of the position (P / 2^55 rounded
    towards the start, about 3 750 for this demo).
  - STEP high >= 250 ns and low >= 250 ns (expect about 0.5 and 0.6 us
    with the parallel step slots, #69); no more than 25 pulses per 50 us
    motion tick; DIR set >= 250 ns before the first
    STEP edge after a change (this demo only moves forward, so DIR changes
    once at most).
  - Tick cost during the stream: unmeasured (the old estimate 80..200
    ticks was wrong: the idle tick alone measured 443 max before ksk-2823);
    must stay below 400.

## 14. Step-burst limit faults cleanly

- [ ] **Closes:** PROPOSED decision "at most 25 steps per motor per motion
  tick" (parallel step slots, docs/decisions.md), blt-dram, ksk-puy1.
- **Equipment:** logic analyser on E STEP PB3 (optional). No motor on E.
- **Do:** start a stream on motor 3 (E) whose first sample takes 26 steps
  (`d1 = 26 << 19` at duration 100, where the wire carries 19 fractional
  bits), then read the latched fault:

  ```sh
  T=$($CLI --serial $DEV call kiseki/clock | tr -dc 0-9)
  $CLI --serial $DEV call kiseki/motion/start \
    "{\"motor\":3,\"seq\":0,\"start\":$(( (T + 8000000) % 4294967296 )),\"end\":false,\"segment\":{\"duration\":100,\"d1\":13631488,\"d2\":0,\"d3\":0}}"
  sleep 2
  $CLI --serial $DEV clear-fault
  ```

  (If `call` rejects the JSON, check the field names in `schema-out/`.)
- **Expected:** the start call returns `Ok`; `clear-fault` prints
  `cleared Fault { source: Motor(3), code: Late, severity: StopMotion, ..., detail: 26 }`.
  On the analyser: exactly one burst of 26 pulses, then nothing. Since
  protocol 8 the start needs `$CLI --serial $DEV driver setup 3 --current 0.3`
  and `$CLI --serial $DEV motor enable 3` first (otherwise
  `Err(DriverUnconfigured)` / `Err(MotorDisabled)`), with 12/24 V on; E
  ENABLE (PD1) stays active after the `StopMotion` fault (faults keep
  holding torque). End with `$CLI --serial $DEV motor disable 3`.
- **Negative case:** repeat with `"d1":-13631488` (after `clear-fault`).
  Expected the same fault with `detail: 26` (magnitude, not `4294967270`),
  one burst of 26 pulses with E DIR (PB4) changed at least 250 ns before the
  first pulse.

## 15. A motor moves

- [ ] **Closes:** blt-2twi ("Stream a move on the Ender 3; position check passes").
- **Equipment:** X motor connected, 12/24 V supply, hand near the power
  switch; carriage away from the end stops (the demo moves ~3 750 microsteps
  forward, a few mm at the default microstepping).
- **Do:** `$CLI --serial $DEV driver setup 0 --current 0.6`, then
  `$CLI --serial $DEV stream`, then `$CLI --serial $DEV motor disable 0`.
- **Expected:** superseded by test 31, which configures the driver first. Run
  31 instead. If this one is run without `driver setup` the driver works on
  power-up defaults with `GCONF.I_scale_analog = 1` and VREF unconnected, so
  the current is undefined (possibly near zero): a silent motor with correct
  STEP pulses in test 13 points at that, not at step generation. After the
  stream the motor **holds torque** (it stays enabled).

## 16. 1200-baud touch lands in Katapult

- [ ] **Closes:** blt-0fv4 ("Tested on the SKR Mini E3").
- **Setup:** Katapult installed on the board (STM32G0B1, USB, 8 KiB offset);
  Kiseki built with `--config-node 'bootloader "katapult" offset=0x2000'` and flashed (by
  Katapult's flashtool, the SD card or the probe). Commands: `fw/README.md`,
  "Flash with Katapult".
- **Do:** start a motor stream or toggle a pin first if possible (so outputs
  are active), then `stty -F $DEV 1200`; `sleep 2; lsusb; ls /dev/serial/by-id/`.
- **Expected:** the Kiseki device disappears and a 1d50:6177 (Katapult)
  device appears; driver enables released and pins off before the reset (logic
  analyser on ENABLE/STEP and the toggled pin). Write down Katapult's
  `/dev/serial/by-id` name in `docs/katapult-interface.md` (currently
  uncertain). A Kiseki image built for `sd-card` must log "bootloader request
  ignored" and stay enumerated.

## 17. Katapult's flashtool flashes Kiseki

- [ ] **Closes:** blt-0fv4.
- **Do:** with the board in Katapult (test 16):
  `python3 flashtool.py -d <katapult dev> -f fw/kiseki.bin`.
- **Expected:** flashtool reports success, the board restarts into Kiseki
  (`usb-Kiseki_Kiseki_device_*` appears, `$CLI --serial $DEV identify` works,
  status LED slow-blinks).

## 18. Round trip Kiseki -> Klipper -> Kiseki

- [ ] **Closes:** blt-0fv4.
- **Do:** touch Kiseki into Katapult (test 16), flash `klipper.bin` with
  flashtool; then from Klipper: `python3 flashtool.py -d <klipper dev> -f
  fw/kiseki.bin` (flashtool reboots Klipper into Katapult by itself).
- **Expected:** Klipper runs after the first flash (its USB device appears);
  Kiseki runs after the second, `identify` works.

## 19. No accidental bootloader entry in normal use

- [ ] **Closes:** blt-0fv4.
- **Do:** run `identify` and `stream` ten times in a row; open and close the
  port with `stty -F $DEV 115200` and with `kiseki-cli`; unplug and replug USB;
  run `stty -F $DEV 1200 -hupcl` (port closed without dropping DTR).
- **Expected:** the board never leaves Kiseki (no 1d50:6177 in `lsusb`, the
  same `/dev/serial/by-id` entry throughout).

## 20. Heater and fan gates from reset through boot; ENN before init

- [ ] **Closes:** review finding "power outputs float" (PROPOSED decision
  "heaters/fans held inactive from boot", docs/decisions.md); blt-p0ew note on
  ENN.
- **Equipment:** logic analyser or scope on the MCU side of the gate buffers:
  HB PC9, HE0 PC8, FAN0 PC6, FAN1 PC7, FAN2 PB15, plus X/Y/Z/E ENABLE (PB14,
  PB11, PB1, PD1). **No heater or fan connected**; 12/24 V on so the MOSFET
  indicator LEDs show the gate state too.
- **Do:** trigger on NRST rising (or power-on); capture 2 s through the
  bootloader and Kiseki's init. Repeat with an SD-card-less power cycle and
  with a probe reset.
- **Observe:** each pin's level from reset until the boot log's
  `held inactive ...` line, and after.
- **Expected:** after Kiseki's init every heater/fan pin is driven low
  (inactive; a high MCU pin turns the load on). Before it (bootloader, reset
  state: analog/hi-Z) the level is set by the board: record whether the
  gate buffers' inputs float, read low (pull-down) or glitch, and whether
  any indicator LED flashes. ENABLE lines: record whether they read high
  (drivers off) while the MCU pins are hi-Z, i.e. whether the board or the
  TMC2209 pulls ENN up. If anything floats or glitches high, open a
  hardware-safety bean.

## 21. PS-ON (PC13) stays undriven

- [ ] **Closes:** decision "`output`s left hi-Z" (PS-ON: user correction
  2026-11-26, bean blt-c07b: a generic output intended to drive an external
  PSU, no board-defined active level).
- **Equipment:** multimeter or scope on J6 (PC13); nothing attached to J6.
- **Do:** measure J6 signal to GND with a 100 k resistor to 3.3 V and then to
  GND (pull test) after boot, and during the reset/boot window (as test 20).
- **Expected:** the pin follows the test resistor both ways (it is not
  driven). Driving it is a printer-config matter (config-named outputs,
  later work); nothing to verify about the board's polarity.

## 22. Panic leaves the outputs safe

- [ ] **Closes:** PROPOSED decision "panic handler forces safe levels".
- **Equipment:** debug probe; logic analyser on X ENABLE PB14 and X STEP
  PB13; no motor.
- **Do:** `(cd fw && cargo run --release --features panic-test)`, then
  `$CLI --serial $DEV stream`. The image panics 0.1 s after a driver becomes
  enabled. Afterwards reflash a normal image.
- **Expected:** log `panic: panic-test: deliberate panic with a motor busy`,
  probe-rs reports a HardFault. PB14 goes high (driver disabled) within
  microseconds of the last STEP pulse and stays high; STEP stays low; the
  status LED is steady on; heater/fan pins stay low. The IWDG is frozen
  while the probe halts the core (DBGMCU), so under probe-rs the board may
  sit there; **repeat without the probe attached** (flash the panic-test
  image, detach, then `stream`): about 0.5 s after the panic the board
  resets (USB re-enumerates, slow blink), and `$CLI --serial $DEV identify`
  prints `independent_watchdog: true` plus the WARNING line. Record on the
  analyser what PB14 and the heater/fan pins do in the reset-to-init
  window (should match test 20).
  A probe attached after the reset finds no panic message (the reset clears
  the log ring); it is there afterwards only with the watchdog off.

## 23. Inputs are readable

- [ ] **Closes:** blt-omot ("inputs on hardware").
- **Equipment:** an endstop switch on X-STOP (or a jumper wire to GND).
- **Do:** for input `I` in 0..5 (0 X-STOP, 1 Y-STOP, 2 Z-STOP, 3 E0-STOP,
  4 PWR-DET, 5 SD-DET), probe its level with an arm that is refused when the
  pin already reads low:

  ```sh
  $CLI --serial $DEV call kiseki/trigger/arm     '{"group":{"group":1,"seq":0},"condition":{"Digital":{"input":0,"level":false,"min_ticks":0}},"alive_ticks":0}'
  $CLI --serial $DEV call kiseki/group/disarm '{"group":1,"seq":0}'
  ```

  `{"Err":"AlreadyTriggered"}` = the pin reads low; `{"Ok":...}` = high (then
  disarm). Repeat with the switch pressed / released.
- **Expected:** X/Y/Z/E0-STOP read high open and low when shorted to GND
  (10 k pull-ups). Note which level a *pressed* Ender 3 switch gives: that is
  the `level` the host's homing condition must use. PWR-DET floats (board
  has no pull, MCU pull off): any reading is acceptable, record it. SD-DET:
  record the level with and without a card (board file UNVERIFIED).

## 24. Local stop latency (endstop edge -> last step)

- [ ] **Closes:** blt-omot ("local stop latency measured").
- **Equipment:** logic analyser on X-STOP (PC0, the connector signal), X STEP
  PB13, X ENABLE PB14; firmware built with `--config-node 'firmware { spare-pins "IO.1" }'`; a wire
  from header IO pin 1 (PD5) to the X-STOP signal pin (the board's 10 k
  pull-up holds it high; PD5 drives it low on the first toggle). No motor.
- **Do:** set PD5 low-active trigger: join motor 0 to group 2, arm X-STOP at
  level low, start the demo stream in the background, and schedule the
  toggle 0.25 s later (the stream lasts about 0.5 s):

  ```sh
  $CLI --serial $DEV call kiseki/pin/toggle "{"pin":0,"tick":$(( ($($CLI --serial $DEV call kiseki/clock | tr -dc 0-9) + 8000000) % 4294967296 ))}"
  sleep 1.5                                  # PD5 now high: X-STOP reads high
  $CLI --serial $DEV call kiseki/group/join '{"group":{"group":2,"seq":0},"motors":1,"keepalive_ticks":0}'
  $CLI --serial $DEV call kiseki/trigger/arm     '{"group":{"group":2,"seq":0},"condition":{"Digital":{"input":0,"level":false,"min_ticks":0}},"alive_ticks":0}'
  $CLI --serial $DEV stream &
  sleep 0.3
  $CLI --serial $DEV call kiseki/pin/toggle "{"pin":0,"tick":$(( ($($CLI --serial $DEV call kiseki/clock | tr -dc 0-9) + 1600000) % 4294967296 ))}"
  wait; $CLI --serial $DEV call kiseki/group/disarm '{"group":2,"seq":0}'
  ```

  (The first toggle drives PD5 high from its inactive low, so X-STOP is high
  before arming; the second pulls it low during the stream. `stream` then
  fails with a `GroupStopped`-style error: expected.)
- **Observe:** time from the X-STOP falling edge to the last STEP rising
  edge; whether any STEP edge follows the trigger by more than one motion
  tick.
- **Expected:** the trigger is checked in the SysTick interrupt right after
  the motion samples (`Device::poll`: `run_motion` then `run_groups`), so
  the motor stops in the motion tick that first sees the low level: at most
  one more sample (<= one motion tick, 100 us on a G0 burst image, 50 us on the H723, + one burst) after the edge, plus interrupt
  latency. The disarm reply reports `triggered` with a tick within 400
  device ticks after the edge. Record the latency over 10 runs in blt-omot.

## 25. Relayed stop latency

- [ ] Superseded by test 32 (the relay now runs over real serial and CAN
  links, blt-c2gb).

## 26. Enable-to-first-step delay

- [ ] **Closes:** blt-p0ew (enable timing note).
- **Equipment:** logic analyser on X ENABLE PB14 and X STEP PB13.
- **Do:** after test 30 (driver configured, motor supply on, motor
  connected), capture ENABLE, STEP and, if available, a current probe on one
  X coil. Run `$CLI --serial $DEV motor disable 0`, then
  `$CLI --serial $DEV move 0 1600 2` (enables, sleeps `ENABLE_SETTLE` =
  130 ms, then starts 50 ms ahead). Then measure the minimum the driver
  needs: build a host-side experiment by hand with
  `motor enable 0` followed immediately by `call kiseki/motion/start` with a
  start tick 1, 5, 20 ms after the `EnableAck.since` tick, in StealthChop and
  in SpreadCycle (`driver setup 0 ... --spreadcycle`).
- **Observe:** ENABLE falling to first STEP rising; whether the first steps
  are lost (position check still passes on the host side: it only checks
  pulses; watch the motor or count with an encoder/marker); coil current
  ramp after ENABLE.
  End with `$CLI --serial $DEV motor disable 0`.
- **Expected:** the gap from `move` is >= 180 ms. The datasheet states no
  ENN-to-STEP time; the only related figure is StealthChop's standstill
  tuning AT#1 (<= 130 ms at standstill with run current, datasheet Rev. 1.08
  section 6.1, p. 38), which is what `ENABLE_SETTLE` uses. Record the
  shortest gap at which no step is lost, per chopper mode, in bean blt-p0ew;
  shorten `kiseki_host::tmc2209::ENABLE_SETTLE` if the data allow
  (decision "enable settle is host-side", docs/decisions.md).

## 27. Driver bus: echo, IOIN and VERSION of all four TMC2209s

**Image:** the config's image, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** motors 0..3 at addresses 0, 2, 1, 3; IOIN 0x21000041/49/45/4d (VERSION 0x21, ENN 1). No BadEcho/BadCrc/NoReply. PASSED (no analyser on the bus; the power-up IFCNT = 1 check not done).

- [ ] **Closes:** blt-7gto ("Hardware check: read back IFCNT/GSTAT").
- **Equipment:** 12/24 V motor supply on (the TMC2209 logic runs from it,
  see test 28). No motor needed. Optional: logic analyser on PC10 (TX4) and
  PC11 (RX4) to confirm the baud rate and back-to-back bytes.
- **Do:**

  ```sh
  for m in 0 1 2 3; do $CLI --serial $DEV driver info $m; $CLI --serial $DEV driver read $m ioin; done
  ```

- **Expected:** `driver info` prints `Tmc2209 at address 0, 2, 1, 3` for
  motors 0..3 (X, Y, Z, E; board file `uart-bus "TMC" address=`). Each
  `ioin` read prints a value whose top byte is `0x21` (VERSION, datasheet
  p. 25), bit 0 (ENN) = 1 while disabled. On the analyser: 115200 baud 8N1,
  the 4-byte request and the 8-byte reply on the same line, the reply
  starting 8 bit times (default SENDDELAY) after the request on the first
  read; after `driver setup` (test 30) 24 bit times. The first `driver
  setup` after power-up runs its SLAVECONF write under the default
  SENDDELAY, which the datasheet says not to use with several drivers on
  one bus (pp. 19, 24): check that it is counted (`driver read 0 ifcnt` =
  1 after a fresh power-up and one `driver write 0 slaveconf 0x200`); if
  not, record it (bean blt-7gto). Record any `BadEcho`,
  `BadCrc` or `NoReply` with the motor number.

## 28. Driver bus with motor supply (VM) absent: USB power only

- [ ] **Closes:** blt-7gto (bench behaviour without VM).
- **Equipment:** USB only, **no 12/24 V**.
- **Do:** `$CLI --serial $DEV driver read 0 ioin`, `driver setup 0 --current 0.5`,
  `motor enable 0`, `motor disable 0`.
- **Expected:** `driver read` fails with `driver register access failed:
  NoReply` (not `BadEcho`: the MCU's own bytes still echo through the
  resistors, so the echo check passes and the bus wiring is shown fine). The
  datasheet says VCC_IO "does not supply IC logic part" (p. 10); the logic is
  fed from the internal 5 V regulator off VS. `driver setup` fails the same
  way at its first read. `motor enable 0` fails with "motor 0: driver not
  configured ... run `kiseki-cli driver setup 0`" (protocol 8 gate);
  `motor disable 0` succeeds. Record if instead the line is held low (echo fails: `BadEcho`), which
  would mean an unpowered TMC2209 clamps PDN_UART. Then switch VM on and
  repeat test 27 without a reset: expect it to work and test 30's
  `was reset true` (GSTAT.reset after power-up).

## 29. IFCNT increments on every accepted write

**Image:** the config's image, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** IFCNT 12 -> 13 -> 14 on motor 0, motor 1 unchanged at 12. PASSED.

- [ ] **Closes:** blt-7gto (IFCNT check).
- **Equipment:** motor supply on.
- **Do:**

  ```sh
  $CLI --serial $DEV driver read 0 ifcnt
  $CLI --serial $DEV driver write 0 gconf 0x1c0
  $CLI --serial $DEV driver write 0 gconf 0x1c0
  $CLI --serial $DEV driver read 0 ifcnt
  $CLI --serial $DEV driver read 1 ifcnt
  ```

- **Expected:** each `driver write` prints `IFCNT now N` with N one higher
  than the previous; the final read of motor 0 is the first value + 2
  (mod 256), motor 1's counter is unchanged by motor 0's writes. A write that
  fails with `write of register 0x00 not counted` is a lost datagram: record
  it.

## 30. Set current and microsteps, read back, check status

**Image:** the config's image, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** (without enable) `driver setup --current 0.58` gives run 0.552 A, hold 0.276 A, vsense 0, IHOLD_IRUN 0x00080904, CHOPCONF 0x14010045 (0.58 A is just below the 0.581 A step: correct rounding down); 0.65 A gives 0.643 A, vsense 1, 0x00081409. GCONF/CHOPCONF read back equal; status ok, no flags. After enable at standstill CS_ACTUAL = IHOLD (4) at once (the drivers had been at standstill before enable). `--hold 1.0` gives IHOLD = IRUN, CS_ACTUAL 9.

- [ ] **Closes:** blt-7gto (configuration), current formula check.
- **Equipment:** motor supply on; X motor connected; optional clamp meter
  or bench supply current reading.
- **Do:**

  ```sh
  $CLI --serial $DEV driver setup 0 --current 0.6 --microsteps 16
  $CLI --serial $DEV driver read 0 gconf
  $CLI --serial $DEV driver read 0 chopconf
  $CLI --serial $DEV motor enable 0
  $CLI --serial $DEV driver status 0     # right away: CS_ACTUAL = IRUN
  sleep 3
  $CLI --serial $DEV driver status 0     # after the ramp: CS_ACTUAL = IHOLD
  $CLI --serial $DEV driver read 0 ioin
  $CLI --serial $DEV driver setup 0 --current 1.2   # refused: motor enabled
  $CLI --serial $DEV motor disable 0
  ```

- **Expected:** `driver setup` prints `run 0.581 A, hold 0.275 A rms (sense
  0.11 ohm), 16 microsteps (interpolated), StealthChop; GCONF 0x000001c0
  CHOPCONF 0x14030045 IHOLD_IRUN 0x00081208; IFCNT N; was reset true`
  (vsense 1, IRUN 18, IHOLD 8; the current is rounded down) and N = previous
  IFCNT + 6; `gconf` and `chopconf` read back the same values. After enable:
  `status ok`, `stealth true`, `standstill true`; `CS_ACTUAL` 18 (IRUN)
  right after enabling, 8 (IHOLD) after the standstill ramp: TPOWERDOWN
  (20 x 2^18 clocks = 0.44 s at 12 MHz, p. 28) plus IHOLDDELAY 8 x 2^18
  clocks per current step for 10 steps (18 -> 8, about 1.75 s, pp. 28 and
  53-54), about 2.2 s in total, so after `sleep 3`; `ioin` bit 0 = 0 (ENN
  low). The motor holds (hard to turn by hand). The second `driver setup`
  fails with "motor 0 is enabled: release it first". Then, released,
  repeat with `--current 1.2` (expect `run 1.160 A`, CHOPCONF
  0x14010045 = vsense 0, IHOLD_IRUN 0x00081409) and with `--spreadcycle`
  (GCONF 0x000001c4, CHOPCONF 0x14030005, `stealth false`). If measuring
  supply current, record it against the computed RMS. Note: `IHOLD_IRUN` is
  write-only (datasheet p. 28); only IFCNT and CS_ACTUAL confirm it.

## 31. Enable and move X slowly

**Image:** the config's image, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** X `move 0 400 2` / `move 0 -400 2`: bit-exact, final position 0.000, smooth and quiet (StealthChop), about 5 mm each way by eye (not measured). Positive microsteps (DIR active) move the head LEFT on this Ender (invert-direction #true for +X = right). Y the same: positive moves the bed to the BACK (invert-direction #true). Z was enabled first (belted Z needs holding). PASSED.

- [ ] **Closes:** blt-2twi ("Stream a move on the Ender 3; position check
  passes"), blt-p0ew (explicit enable), test 15.
- **Equipment:** X motor connected, 12/24 V supply, hand near the power
  switch; carriage in the middle of the X axis (the move is 1/4 to 1 turn).
- **Do:**

  ```sh
  $CLI --serial $DEV motor disable 0     # setup needs a released motor
  $CLI --serial $DEV driver setup 0 --current 0.6 --microsteps 16
  $CLI --serial $DEV move 0 800 2       # 800 microsteps = 50 full steps = 1/4 turn, 2 s
  $CLI --serial $DEV move 0 -800 2      # back
  $CLI --serial $DEV move 0 3200 4      # one turn (200-step motor), 4 s
  $CLI --serial $DEV driver status 0
  $CLI --serial $DEV motor disable 0
  ```

- **Expected:** each `move` prints `moved ~N microsteps ... (bit-exact)`; the
  carriage moves smoothly and quietly (StealthChop): with a GT2 20-tooth
  pulley (40 mm per turn; check the Ender 3's) 1/4 turn is 10 mm and one
  turn 40 mm, and comes back to the start after the second move; it
  holds torque between moves; `status ok` after; after `motor disable` the
  carriage can be pushed by hand. Record direction (positive microsteps =
  DIR active) for the printer config.

## 32. Relayed stop latency on real links

- [ ] **Closes:** blt-omot ("relayed path"), blt-c2gb ("hardware check").
- **Needs:** a second Kiseki device carrying the endstop: the CAN toolhead
  (EBB36 or similar) behind the USB-CAN adapter once its firmware exists, or
  a second board on USB. The SKR carries the motors (Z, or X for a bench
  test without the printer moving into anything).
- **Equipment:** logic analyser on the endstop signal at the sensor board
  and on the moving motor's STEP pin on the SKR (PB13 for X). A switch or a
  spare pin wired to the endstop to make the edge.
- **Do:** with the axis well away from its end, move towards the switch and
  close it by hand (or with a scheduled toggle on the sensor board's spare
  pin) mid-move:

  ```sh
  # sensor on CAN (kiseki-cli built with --features socketcan; can0 up at 1 Mbit/s;
  # the toolhead is found by discovery: --sensor-id <its id>, or alone on the bus):
  $CLI home --sensor-can can0 --sensor-id <toolhead id> --motor-serial $DEV --motors 0 --input 0 --level low \
      --distance -8000 --speed 4000
  # or sensor on a second USB device:
  $CLI home --sensor-serial $DEV2 --motor-serial $DEV --motors 0 --input 0 --level low \
      --distance -8000 --speed 4000
  ```

  Run 10 times idle, 10 times with a CPU load on the host (`cargo build` in a
  loop, or `stress -c $(nproc)`), and 10 under load with `--rt-priority 50`
  (needs `CAP_SYS_NICE` or an rtprio limit; without it the CLI prints a note
  and runs normally).
- **Observe:** endstop edge -> last STEP edge on the analyser; the printed
  `stop latency` (from the trigger tick to the motor device's stop tick
  through both clock models), `host relay` (Triggered read -> stop written)
  and overshoot.
- **Expected:** outcome `Triggered`, stop cause `StopMessage`. Analyser
  latency = sensor sampling (<= 1 motion tick) + toolhead -> host (CAN frame
  + adapter USB polling, about 0.2 to 1 ms) + host relay (under 0.1 ms
  idle; on ptys it measured 0.03 to 0.12 ms) + host -> SKR (USB full-speed
  frame, about 1 ms) + one motion tick: about 1 to 3 ms. The printed
  latency matches the analyser within the printed reference uncertainty.
  Overshoot = latency x speed. Load should not add more than a few ms; with
  `--rt-priority` less. Record all three sets in blt-omot.

## 33. Sensor device unplugged mid-move

- [ ] **Closes:** blt-c2gb ("link loss on hardware").
- **Needs:** as test 32; axis far from its ends (the move must not reach
  anything when no stop comes).
- **Equipment:** logic analyser on the moving motor's STEP pin and, as the
  event marker, on the USB-CAN adapter's (or second board's) USB 5 V through
  a divider if the analyser is not 5 V tolerant.
- **Do:** start a long move that never triggers (switch open), then:
  (a) pull the USB-CAN adapter (or the second board's USB cable);
  (b) repeat, pulling the CAN cable at the toolhead instead (link silent,
  no error on the host).

  ```sh
  $CLI home --sensor-can can0 --sensor-id <toolhead id> --motor-serial $DEV --motors 0 --input 0 --level low \
      --distance -40000 --speed 4000
  ```

- **Expected:** (a) the host sees the link error, sends the group stop at
  once and `home` fails with `link: ...`; STEP stops within a few ms of the
  5 V edge. (b) no error on the host until the SKR's keepalive (50 ms
  default) stops the group; `home` reports `Fault(KeepaliveLost)` and the
  sensor device as unreachable; STEP stops within about 55 ms of the last
  keepalive (the analyser's CAN decoder on the adapter side shows the last
  `trigger/alive`). In both cases `$CLI --serial $DEV clear-fault` then
  works and the SKR moves normally again.

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** the Eddy USB (the sensor device) unplugged by hand during the stepped approach of `home z` from Z 25 at 5 mm/s: the machine faulted `homing z: device fault KeepaliveLost on Group(1) during the eddy probe approach (motion stopped)`, `main` connected, `eddy` `link lost (BrokenPipe)`; Z stayed energised. After replugging: `reconnect` brought both up and latched on the `KeepaliveLost` the SKR still held (cleared), `recover`, `enable`, `home x y` worked, the probe read again. Stop distance and latency not measured.

## 34. Link-delay asymmetry between the USB and the CAN path

- [ ] **Closes:** blt-yumy ("measured on hardware").
- **Needs:** the SKR on USB and the toolhead behind the USB-CAN adapter
  (or any two Kiseki devices), each with a spare output pin (SKR: header IO
  pin 1 = PD5, exposed as toggle pin 0 with `--config-node 'firmware { spare-pins "IO.1" }'`; on
  the toolhead a free pin exposed the same way, also index 0 when it is the
  only spare pin).
- **Equipment:** logic analyser only, one channel on each spare pin, common
  ground.
- **Do:**

  ```sh
  $CLI sync-toggle --a-serial $DEV --b-can can0 --pin-a 0 --pin-b 0 --count 50 --period-ms 200
  ```

  Each round re-syncs both clock models (round trips on each link) and
  schedules a toggle on both pins at the same host instant, converted to
  each device's ticks through its own model. Repeat idle and under load.
- **Observe:** for each of the 50 edge pairs, edge B - edge A.
- **Expected:** the scatter (standard deviation) is the clock-sync noise
  plus pin scheduling jitter (test 11; one device tick); it should lie
  inside the printed uncertainties. The **mean** is the systematic part:
  the difference between the two links' midpoint biases (each half that
  link's host->device minus device->host delay; see `docs/triggered-stops.md`,
  "Key idea"), which round trips cannot see and
  which goes straight into a relayed trigger's reference. Record mean and
  spread in blt-yumy; a mean well above the spread justifies a calibrated
  per-link offset (or hardware timestamps) as described there.

## 35. Driver bus survives motion-tick load

- [ ] **Closes:** blt-7gto (UART overrun margin).
- **Why:** the USART interrupt is masked while the motion interrupt holds
  the device lock; one byte at 115200 baud is 87 us, so a motion tick (or a
  USB `handle`) longer than that could overrun the RX register and fail a
  transaction with `Bus`.
- **Equipment:** motor supply on, X motor connected (or none), probe for
  the `motion tick max cost` log line.
- **Do:**

  ```sh
  $CLI --serial $DEV driver setup 0 --current 0.6
  $CLI --serial $DEV driver setup 1 --current 0.6
  $CLI --serial $DEV move 0 6400 10 --poll-driver 1   # 2 turns in 10 s, Y status read back to back
  $CLI --serial $DEV move 0 -6400 2 --poll-driver 1   # faster: more steps per tick
  $CLI --serial $DEV motor disable 0
  ```

- **Expected:** each `move` prints `motor 0 moved; N driver status reads of
  motor 1 ok, 0 failed` (N in the hundreds: one status = two reads, about
  3 ms each plus USB). `motion tick max cost` stays far below 696 device
  ticks (87 us). Any `Bus` error is an RX overrun: record the move speed and
  tick cost.

## 36. Machine bring-up from the printer config

**Image:** the image of the config each step runs: `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` for `ender3-hwtest.kdl`, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` for `ender3-skr-mini.kdl`; the two derive different options, so reflash when you switch (Common setup).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** bring-up from `configs/printers/ender3-hwtest.kdl` (no heaters, no Z endstop): `machine configured (motors released)`; clock at the first status -145.1 ppm, uncertainty 290.9 us (outside the expected +-100 ppm / 250 us; settled to -15 ppm / 84 us with the background service). `endstops`: both open read `low -> open`, pressed `high -> TRIGGERED` for X and Y: `trigger="high"` is right. PASSED (clock first-sample note: ksk-l02j).

- [ ] **Closes:** blt-a9bu (hardware check).
- **Needs:** tests 1-3 and 26-30 passed. Motor supply on, motors
  connected, endstops connected. Edit `configs/printers/ender3-skr-mini.kdl`:
  `path=` = `$DEV`; check `run-current` against the motors' rating.
- **Do:**

  ```sh
  $CLI --config configs/printers/ender3-skr-mini.kdl config     # summary, no errors
  $CLI --config configs/printers/ender3-skr-mini.kdl machine "status"
  $CLI --config configs/printers/ender3-skr-mini.kdl machine "endstops"   # all switches open
  $CLI --config configs/printers/ender3-skr-mini.kdl machine "sleep 5; endstops"   # hold X pressed, then Y, then Z
  ```

- **Expected:** `machine configured (motors released)`; status shows the
  device's clock within about +-100 ppm and an uncertainty below 250 us
  that stays there (the background service samples every 100 ms; the
  `background clock samples` count grows). `endstops` prints each switch
  `open` when open and `TRIGGERED` while pressed; if it is the other way
  round, flip that stepper's `trigger=` in the config **before any
  homing** (`trigger` VERIFY lines). This is the polarity check the
  homing tests rely on. With firmware built from an
  edited board file (or the EBB36's), bring-up fails with the
  `BoardMismatch` message naming the board file and asking to reflash;
  with the USB cable unplugged it fails with `does not answer` within
  about 1 s.

## 37. Driver setup from the config

**Image:** the image of the config each step runs: `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` for `ender3-hwtest.kdl`, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` for `ender3-skr-mini.kdl`; the two derive different options, so reflash when you switch (Common setup).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** `enable` energises X, Y, Z, E together ("a bit of a noticeable clunk" as they energise), all hold; Y at hold current 0.276 A can be pushed by hand (bed mass), X cannot. Driver setup from the config confirmed via `driver setup` read-back (#30). PASSED.

- [ ] **Closes:** blt-a9bu (driver settings from config).
- **Needs:** test 36.
- **Do:**

  ```sh
  $CLI --config configs/printers/ender3-skr-mini.kdl machine "enable; sleep 1; disable"
  $CLI --serial $DEV driver status 0     # and 1, 2
  ```

  (Bring-up configures every driver before `enable`; the second command
  runs after the first has exited, so the drivers are still configured.)
- **Expected:** each motor energises with a holding torque that matches
  0.58 A (hard to turn by hand), and goes slack on `disable`. `driver
  status` shows no errors; `driver read 0 GCONF` has `en_SpreadCycle` 0
  (StealthChop, the default). Measured motor current (clamp meter, if
  available) close to the configured `run-current`.

## 38. Jog every axis: direction and steps per mm

**Image:** the image of the config each step runs: `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` for `ender3-hwtest.kdl`, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` for `ender3-skr-mini.kdl`; the two derive different options, so reflash when you switch (Common setup).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** NOTE: this entry is WRONG where it says the machine refuses moves before homing because of limits: the machine has no knowledge of limits before homing; it refuses unhomed moves (`NotHomed`) and has no way to set an axis position without homing (bean ksk-z3v9). Directions were found with low-level moves instead (#31). Not run as written; Z is not moved in this setup (belted Z, eddy probe homing).

- [ ] **Closes:** blt-65qw (hardware check).
- **Needs:** test 37. Put the axes mid-travel by hand first (motors
  released). The machine refuses moves before homing, so this test homes
  first; if homing (test 39) is not ready, use `move` of test 31 instead.
- **Do:**

  ```sh
  $CLI --config configs/printers/ender3-skr-mini.kdl machine "home; move X100 F3000; move X150; move Y100; move Y150; move Z20 F300; move Z10; position"
  ```

- **Expected:** X moves right (+), Y moves the bed so the nozzle goes
  toward the back (+), Z goes up (+); a ruler shows 50.0 mm for each 50 mm
  X/Y move and 10.0 mm for the Z move (within 0.2 mm). If an axis moves the
  wrong way, flip its `invert-direction`; if the distance is off by a
  factor, fix `rotation-distance`/`microsteps`. `position` prints the
  same microsteps the moves targeted.

## 39. Endstop homing from the config

**Image:** the image of the config each step runs: `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` for `ender3-hwtest.kdl`, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` for `ender3-skr-mini.kdl`; the two derive different options, so reflash when you switch (Common setup).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** `home x`, `home y` once each (10 mm/s, second 2 mm/s, retract 5): `reference shift +0.30 / -0.025 mm, overshoot 0, stop latency 0.00 ms`, end X 5 / Y 5; correct direction, smooth. PASSED once; the 5-repeat repeatability not done; Z not homed.

- [ ] **Closes:** blt-65qw (homing on hardware).
- **Needs:** test 37, endstops wired, the DIAG jumpers removed (the config
  says `jumper "X-DIAG" off` and so on).
- **Do:**

  ```sh
  $CLI --config configs/printers/ender3-skr-mini.kdl machine "endstops"   # every switch reads open (test 36)
  $CLI --config configs/printers/ender3-skr-mini.kdl machine "home x; home y; home z; position"
  ```

  Repeat each axis 5 times from different starting points.
- **Expected:** each axis approaches fast, backs off 5 mm (Z 2 mm),
  approaches slowly, and ends 5 mm (Z 2 mm) from the endstop. The reported
  reference shift of repeated homings agrees within one microstep
  (0.0125 mm X/Y, 0.0025 mm Z); overshoot 0 and stop latency 0 (local
  trigger). Starting with the switch pressed: one back-off, then normal
  homing. The active level of the Ender's switches on this board is not
  confirmed (`trigger="high"` in the example is UNVERIFIED): if homing
  reports `stays triggered` with the switch open, the level is inverted;
  change `trigger=` and repeat. There is no endstop query command yet, so
  this is the check. Record the right level in the example config.

## 40. Host process killed with motors enabled: release after the timeout

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** blt-pqc3 (hardware check: release on host loss).
- **Needs:** test 31 (X motor configured and moving), 12/24 V on, stopwatch
  or phone video; defmt log optional.
- **Do:**

  ```sh
  $CLI --serial $DEV host-timeout          # expect 5 s (boot default)
  $CLI --serial $DEV driver setup 0 --current 0.6
  $CLI --serial $DEV motor enable 0        # prints the 5 s release note
  ```

  Start the stopwatch when the command returns; push the carriage by hand
  every second. Then with a machine session:
  `$CLI --config configs/printers/ender3-skr-mini.kdl machine "home x; sleep 30"`
  and `kill -9` the `kiseki-cli` process during the `sleep`.
- **Expected:** the carriage holds torque for about 5 s after the CLI
  exits, then can be pushed (release at 5 s +- 0.1 s; record the time).
  During the `sleep 30` nothing releases (the clock service keeps the
  device fed); after `kill -9` the motors release about 5 s later. On
  reconnect `$CLI --serial $DEV clear-fault` reports `HostLost` (severity
  `Shutdown`, detail 5000), and `motor enable 0` works without a new
  `driver setup` (the configured flag survives). Repeat the `kill -9`
  and reconnect with a machine session instead
  (`$CLI --config configs/printers/ender3-skr-mini.kdl machine "status"`): bring-up
  prints `warning: device `main` held fault HostLost (System, Shutdown,
  detail 5000) from a previous session; cleared` and continues; `enable`
  then works.

## 41. USB unplugged mid-move: motion stops at once, release after the timeout

- [ ] **Closes:** blt-pqc3 (hardware check: disconnect stops motion).
- **Needs:** test 40; carriage in the middle of X.
- **Do:** `$CLI --serial $DEV move 0 32000 20` (10 turns in 20 s; reduce
  if the axis is short) and pull the USB cable after about 2 s. Repeat
  with Ctrl-C of the CLI instead of unplugging (the port closes, DTR
  drops). Repeat once more and plug the cable back in within 2 s, then run
  `$CLI --serial $DEV clear-fault` at once.
- **Expected:** the carriage stops within one motion tick of the unplug
  (no visible coast; on the logic analyser STEP stops within 1 ms of the
  USB disconnect) and keeps holding; about 5 s after the last host message
  it releases. With Ctrl-C: the same (DTR drop is a session change).
  With the quick replug: it stops, still holds after reconnecting, and
  `clear-fault` reports `HostLost` with severity `StopMotion`, detail 0;
  the motor stays energised as long as a host keeps talking. Note: a board
  powered from USB alone resets on unplug; the TMC2209s then have no logic
  supply anyway; this test needs the 12/24 V supply powering the board.

## 42. Host-loss timeout off and other values

- [ ] **Closes:** blt-pqc3 (hardware check: setting).
- **Do:**

  ```sh
  $CLI --serial $DEV host-timeout 0.5      # rejected (minimum 1 s)
  $CLI --serial $DEV host-timeout 2        # 2 s
  $CLI --serial $DEV motor enable 0        # releases ~2 s after exit
  $CLI --serial $DEV host-timeout off
  $CLI --serial $DEV motor enable 0        # stays energised
  ```

  Leave it for 10 minutes (more than one 537 s wrap of the device tick),
  then `$CLI --serial $DEV motor disable 0`. Reset the board (or replug a
  USB-powered one) and run `$CLI --serial $DEV host-timeout`.
- **Expected:** 0.5 is refused with the allowed range; with 2 s the
  release comes after about 2 s; with `off` the motor holds for the whole
  10 minutes; after a reset the timeout is 5 s again.

## 43. Ctrl-C (SIGINT) and SIGTERM mid-move

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** blt-qxvy review item 8 (exit paths).
- **Needs:** tests 36-39. Head mid-travel, homed.
- **Do:**

  ```sh
  $CLI --config configs/printers/ender3-skr-mini.kdl machine "home; move X200 F1200"
  # press Ctrl-C about 2 s into the X move; then: echo $?
  ```

  Repeat with `kill -TERM <pid>` from a second terminal, then with
  `kill -KILL <pid>`. Then press Ctrl-C during a homing approach
  (`machine "home z"`, about 2 s in; the Z approach can take ~50 s), and
  once during bring-up (right after starting the command).
- **Expected:** SIGINT and SIGTERM: the X motor stops within about 20 ms
  of the signal (logic analyser on X STEP, or by eye: no further travel),
  the CLI prints `signal: halting every device and releasing the motors`,
  every motor goes slack right after (driver ENABLE inactive), exit code
  130. During the Z homing approach: Z stops at once (not at the end of
  the approach), the CLI exits within about 0.5 s with code 130, Z is not
  homed. During bring-up: bring-up finishes, the machine shuts down, exit
  130, nothing stays energised. SIGKILL (USB): the kernel closes the port,
  DTR drops and the firmware stops the move at once (the head does not
  reach X200) and keeps the motors energised; after the host-loss timeout
  (5 s default) every motor goes slack, and the next bring-up warns that
  the latched `HostLost` fault (`StopMotion`, detail 0) was cleared. (On
  CAN the queued move would instead run to its end before the release.)

## 44. Watchdog resets a hung executor; reset cause reported

- [ ] **Closes:** ksk-898b ("induced hang").
- **Equipment:** logic analyser on X ENABLE PB14 and the status LED (PD8)
  optional; no probe attached (a halted core freezes the IWDG, see 22).
- **Do:** `cargo build-fw btt-skr-mini-e3-v3.0 --board --features watchdog-test`, flash
  it, open a session (`$CLI --serial $DEV identify`) and within 10 s of boot
  `$CLI --serial $DEV host-timeout off; $CLI --serial $DEV motor enable 0`
  (needs `driver setup 0` first, VM on; skip the enable without VM).
- **Expected:** 10 s after boot the image spins in thread mode with SysTick
  still running (log "watchdog-test: hanging the executor"); about 0.5 s
  later (0.45..0.6 s with LSI tolerance) the chip resets: USB re-enumerates,
  the LED restarts the slow blink, PB14 goes inactive at the reset (hi-Z,
  then driven inactive at init). The next `identify` prints
  `reset_cause: { independent_watchdog: true, pin: true, ... }` and the
  WARNING line; the one after a normal reset does not (flags cleared).
  It repeats every ~10.5 s (expected for this test image). Reflash a
  normal image afterwards and check `identify` shows `watchdog: true` and
  no watchdog flag after a plain power cycle (`power: true`).

## 45. Katapult still flashes after the IWDG was running

**Result 2026-12-02 (hardware session, SKR in the Ender 3, main 179354fd; images `btt-skr-mini-e3-v3.0 --board` with the board's id baked, watchdog on 0x4d890e3285aaca69, watchdog off 0x2834fa587458030c):** PASSED for the software entry: the IWDG does not survive the reset into Katapult on the STM32G0B1. After `kiseki-cli bootloader` on the watchdog-on image (polled every 0.29 s for 12 s, two rounds, the same both times): Kiseki device gone at 0.30 s, Katapult (1d50:6177) in `lsusb` at 0.59 s, its serial node at 0.88 s, still enumerated at every sample to 11.9 s; the first flash started after it had waited over 30 s and completed (watchdog-off image), then the watchdog-on image, the request and 10 s watch again, and a second flash completed. `identify` never showed `independent_watchdog: true`. Flashed with Kiseki's own Katapult client (`cargo build-fw ... --flash`, its first hardware run: four flashes, each back under the id with the expected build hash; it prints nothing after "entering Katapult" on success, and `--port` without a terminal needs `--yes`). Not done: the `stty` touch and the reset-button double press; the EBB36 (#88). The default for `katapult` builds is not flipped yet (ksk-6yzp).

- [x] **Closes:** ksk-898b ("Katapult with IWDG"); the UNVERIFIED reset fact
  in `docs/katapult-interface.md`. **When it passes, the default for
  `katapult` builds flips to watchdog on** (build.rs, fw/README,
  decisions.md). Since 2026-11-27 every board file assumes Katapult, so
  until this passes **no default image heats on any board** (override:
  `--config-node 'heat-without-watchdog #true'`). Repeat it on the EBB36 (CAN Katapult,
  #88) once it passes on the SKR.
- **Have an SWD probe on hand** (probe-rs can flash the board: `cd fw &&
  cargo run --release`). If the IWDG survives the reset, this test makes
  Katapult's software entry unusable for that image; see Recovery (power
  cycle + button/double-reset first, the probe last).
- **Setup:** as test 16 (Katapult installed); image built with
  `--config-node 'bootloader "katapult" offset=0x2000' --config-node 'firmware { watchdog #true }'` (the build prints
  the IWDG warning). `identify` shows `watchdog: true`.
- **Do:** `$CLI --serial $DEV bootloader`; then watch `lsusb` for **at
  least 10 s** before starting flashtool (twenty IWDG timeouts); then flash
  a **`--config-node 'firmware { watchdog #false }'`** Katapult image (so a failure here leaves a
  flashable board) and let it run to the end. If that worked, repeat with
  the `stty` touch (test 16) and with a reset-button double press.
- **Pass:** Katapult (1d50:6177) stays enumerated the whole 10 s and the
  flash completes. Then flash a `--config-node 'firmware { watchdog #true }'` image and repeat once
  more (bootloader -> wait 10 s -> flash) to confirm.
- **Failure looks like:** about 0.5 s after Katapult appears it vanishes
  again and the Kiseki device comes back (Katapult had already cleared its
  request slot, so after the IWDG reset the application starts);
  `identify` then shows `reset_cause` with `independent_watchdog: true`.
  Every later `bootloader` / stty touch ends the same way: this image can
  no longer be flashed through Katapult.
- **Recovery** (software cannot stop a started IWDG, RM0444 §28.3.1):
  (a) **power-cycle** the board: a power-on reset certainly stops the IWDG,
  and the application has not run yet, so Katapult starts with the watchdog
  off; enter Katapult right then, before Kiseki starts: hold the bootloader
  button through power-on (if that Katapult build has one), or press reset
  once within Katapult's ~0.5 s double-reset window after power-on (if built
  with double-reset detection; the power-on counts as the first reset); then
  flash a `--config-node 'firmware { watchdog #false }'` image. (b) A plain double press of reset
  **without** the power cycle does not help: the first press already reboots
  into Kiseki, which starts the IWDG, and a pin reset is just another system
  reset. (c) SWD (`cd fw && KISEKI_BOOTLOADER=katapult@0x2000
  KISEKI_WATCHDOG=off cargo run --release`, writes only from `0x0800_2000`)
  is the last resort.
  Record
  the outcome in `docs/katapult-interface.md` and open a bean if it failed.

## 46. Reboot-to-bootloader endpoint

- [ ] **Closes:** ksk-79bs.
- **Do:** (a) Katapult image: `$CLI --serial $DEV bootloader`; (b) during a
  `stream` from a second terminal; (c) SD-card image: same command.
- **Expected:** (a) prints `device accepted: resetting into Katapult in 100
  ms` and the flashtool hint; within ~0.2 s the Kiseki device disappears and
  Katapult appears; ENABLE lines inactive before the reset. (b) refused
  `MotorsMoving` while the stream runs, the stream continues. (c) refused
  `NotSupported`, device keeps running.


## 47. Z probe on a header pin with the MCU pull

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** blt-hrs4 (header-pin trigger inputs, pull configuration).
- **Needs:** tests 36-39. An NPN (open-collector) inductive probe or a
  plain switch to GND on the SKR `Z-PROBE` header, pin 2 (PC14).
- **Do:** in `configs/printers/ender3-skr-mini.kdl` set axis Z's endstop to
  `endstop "main:Z-PROBE.2" trigger="low"` (the board default MCU pull
  for PC14 is up). Run `machine "endstops"` with the probe open and
  triggered; then `machine "home z"`. Repeat with `pull="none"`.
- **Expected:** with the default pull: open reads `high -> open`,
  triggered `low -> TRIGGERED`, and Z homes. With `pull="none"` the
  config loader warns that the open input floats, and the reading is
  unreliable (often stuck low = TRIGGERED, and homing refuses with "stays
  triggered"). On the EBB36: the same with `endstop "tool:Probe.1"` (4.7K
  pull-up on the board; works with `pull="none"` too).

## 48. External versus internal pulls: measure the board facts

- [ ] **Closes:** the UNVERIFIED pull facts in both board files.
- **Needs:** multimeter or logic analyser, powered boards, nothing
  plugged into the measured pins, firmware with the host connected (so
  the pins are configured as the printer config says).
- **Do:** with the input released (not used by the config), measure each
  input pin to GND and to 3.3V: SKR X/Y/Z/E0-STOP, PWR-DET (PC12),
  Z-PROBE pin 2 (PC14), SD-DET; EBB36 PB5/PB6/PB7 and Probe pin 1 (PB8).
  Then configure one with `pull="up"` and once `pull="down"` (temporary
  printer config) and measure the voltage of the open pin.
- **Expected:** an external pull-up shows as about 3.3 V on the open pin
  with the MCU pull off (SKR endstops 10K, EBB36 endstop 10K, EBB36 PB8
  4.7K); PC14 and PC12 float (no external pull) and read about 3.3 V only
  with `pull="up"`. Record any difference in the board files
  (`external-pull=`, and the default `pull=`), which changes the board
  hash.

## 49. USB serial number is the device id; USB by id; stable identify

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** ksk-v79r (hardware check, USB part).
- **Needs:** test 1 (flashing). Firmware from this change.
- **Do:**

  ```sh
  ls -l /dev/serial/by-id/
  $CLI devices                 # by name, opens nothing
  $CLI devices --usb-details   # opens each port: no host running
  $CLI --serial /dev/serial/by-id/usb-Kiseki_Kiseki_device_*-if00 identify
  # rebuild with an override and flash it:
  cargo build-fw btt-skr-mini-e3-v3.0 --board --config-node 'link "usb" id="bench-main"'
  cargo build-fw btt-skr-mini-e3-v3.0 --board --config-node 'link "usb" id="Bad_Id"'   # must fail
  ls -l /dev/serial/by-id/
  # printer config with `link "usb" id="bench-main"` instead of path=:
  $CLI --config configs/printers/ender3-skr-mini.kdl machine status
  ```
- **Expected:** the by-id entry is
  `usb-Kiseki_Kiseki_device_<12 base-32 chars>-if00` (no `i l o u`); the
  defmt log prints the same `device id ... (from the UID)`; `devices` lists
  the id and path, `--usb-details` adds board hash, firmware version and
  `compatible`; the id survives a
  power cycle and is the same after reflashing the same chip. With the
  override the entry becomes `usb-Kiseki_Kiseki_device_bench-main-if00`
  and the log says `(KISEKI_DEVICE_ID)`; the bad id stops the build with
  the charset message. The machine finds the board by id; with a wrong id
  in the config bring-up says `no Kiseki USB device with id ...` and lists
  the ids found. Flash firmware with an older schema (a build from before
  this change will not do: it has no stable identify; use a later
  schema-changing build) and check `devices --usb-details` says
  `INCOMPATIBLE ... reflash`.

## 50. CAN discovery with real adapters (when CAN firmware exists)

- [ ] **Closes:** ksk-v79r (hardware check, CAN part); needs the CAN
  firmware (blt-1x5e, ksk-11xe).
- **Needs:** two CAN boards (e.g. EBB36) on one bus with a USB-CAN adapter
  or a CAN bridge mainboard, `can0` up at 1 Mbit/s (`ip link set can0 type
  can bitrate 1000000`, firmware built with the default
  `bitrate=` of the `--config-node` link); `kiseki-cli` built
  with `--features socketcan` (`cargo build -p kiseki-cli --features
  socketcan`); `candump can0` in a second terminal.
- **Do:**

  ```sh
  $CLI devices --can can0                  # passive: nothing changes
  $CLI devices --can can0 --reset          # resets node ids, then lists
  $CLI --config <printer with both by id> machine status    # bring-up
  # with that machine session running, in another terminal:
  $CLI devices --can can0                  # passive, does not disturb it
  $CLI devices --can can0 --reset          # must refuse: devices answer busy
  # stop the machine session (Ctrl-C) and at once:
  $CLI devices --can can0 --reset          # waits ~5 s (host-loss timeout), then resets
  # power a third board while the session runs, then run devices again;
  # give two boards the same --config-node 'link "usb" id="and"' run devices once more.
  ```
- **Expected:** the passive scan lists every board with id, board hash,
  firmware, `compatible` and node `-` before bring-up, the assigned node
  after it; candump shows only frames on 0x7E0, 0x7D0..0x7DF, 0x700..0x740
  and 0x7E2 (no reset `7E0#01`, nothing on 0x100..0x17F) during a passive
  scan, and no error frames (`ip -details -statistics link show can0`: no
  bus errors, ERROR-ACTIVE). During the running session the passive scan
  leaves it undisturbed (candump: no `7E0#01`), the devices' host-loss
  timeout still runs (no session traffic means they release after 5 s even
  with repeated scans), and `--reset` refuses (busy answers `7E3#8100`);
  right after the session stops it waits, printing progress, until the
  devices time out, then resets;
  bring-up shows `7E0#01`, the search, `7E1` acknowledgements, then traffic
  on 0x100..0x103. The hot-plugged board sends nothing until queried and
  is listed unassigned. Duplicate ids are listed with a warning; bring-up
  of a config naming that id fails. A whole passive scan of two boards
  takes well under 1 s.

## Thermal (51-61)

**#52 (and #61's first half) gate every other thermal test: run them with
the heaters DISCONNECTED; connect a heater only after both pass.**

All on the SKR Mini E3 V3.0. On the user's Ender 3 tests 51-61 and 63 use
`configs/printers/ender3-heat-hwtest.kdl` (the wired machine of
`ender3-hwtest.kdl` plus the two heaters, FAN0 bound to the hotend,
first-run targets at most 220 / 70; its header lists what must pass before
the first heat-up); `configs/printers/ender3-skr-mini.kdl` is the
generic example (`$M = kiseki-cli --config configs/printers/ender3-heat-hwtest.kdl machine`
or with the example). Design:
`docs/thermal.md`. Keep one hand on the power switch for every test that
heats; never leave a heating printer alone. Bean ksk-ps5w closes when all
pass.

## 51. ADC reads a known resistor and room temperature

**Image:** the image of the config each step runs: `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` for `ender3-hwtest.kdl`, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` for `ender3-skr-mini.kdl`; the two derive different options, so reflash when you switch (Common setup).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** thermistors only (both EPCOS B57560G104F, configured as `temperature-sensor`, no heater): hotend 21.3 °C, bed 21.6 °C; 60 s at 1 Hz: hotend 21.0..21.6 (mean 21.31), bed 21.3..21.7 (mean 21.48); the user's room thermometer agrees. Noise +-0.3 °C: met. Known-resistor part not done.

- [ ] **Closes:** ksk-ps5w (ADC path).
- **Needs:** firmware with this branch flashed (with the IWDG: `--config-node 'firmware { watchdog #true }'` for Katapult builds, else heating is refused), 24 V off (USB power is
  enough), thermistors unplugged, a 10 kΩ and a 100 kΩ 1 % resistor.
- **Do:** plug the 100 kΩ resistor into TH0 and the 10 kΩ into THB, run
  `$M "temps"`; then plug both thermistors back and run `$M "temps"` again
  after the printer has stood at room temperature for an hour (room
  thermometer next to it).
- **Expected:** 100 kΩ reads 25 °C ± 1 on an `ntc-100k-3950` /
  `epcos-b57560g104f` heater (R25 = 100 kΩ); 10 kΩ reads 87.7 °C on the
  3950 beta curve (85.4 °C on the EPCOS table) ± 1 (resistor tolerance);
  with the thermistors, both read
  room temperature ± 3 °C. Note the RTT log line listing the ADC channels
  (`ADC ["TH0", "THB"]`). Readings steady to ± 0.3 °C at room
  temperature (noise).

## 52. Heater output polarity with a multimeter, BEFORE connecting a heater

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

**Result 2026-12-02 (hardware session, SKR in the Ender 3, main 179354fd, `configs/printers/ender3-heat-hwtest.kdl` with the watchdog on, build hash 0x4d890e3285aaca69):** PASSED by the thermistors, heaters connected (user decision 2026-12-02: no meter or LED measurement; the board's LEDs are not visible under the printer). Bring-up with no target, 30 s: hotend 23.5..23.6 °C, bed 23.4..23.5 °C, duty 0 %. `heat hotend 40` for 5 s (duty 100 %): hotend 23.6 -> 29.8 °C; after `heat hotend 0`: 35.7 °C at 3 s, 37.5 °C at 6 s, 37.9 °C at 10 s (rise ending); bed 23.4..23.7 °C throughout. HB with a target was not exercised here (bed heat-up: test 55).

- [x] **Closes:** ksk-ps5w (output polarity).
- **Needs:** heater cartridge and bed DISCONNECTED (screw terminals
  empty), 24 V on, multimeter on the HE0 and HB terminals.
- **Do:** power up, `$M "temps"` (no target), measure both terminals for
  10 s; then `$M "heat bed 40; sleep 5; temps; heat bed 0; sleep 2"`
  measuring HB, and the same with `heat hotend 60` measuring HE0.
- **Expected:** 0 V on both at boot and with no target (the outputs are
  held inactive from the first instruction after init; the indicator LEDs
  stay dark). With a target the meter shows the supply voltage (a DC
  meter averages the 100 ms time-proportioning to about the supply on
  bang-bang full power) and the LED lights; after `heat ... 0` it reads 0
  within 0.3 s. Any voltage at boot: STOP, do not connect a heater
  (wrong active level in the board file).

## 53. Sensor faults by unplugging

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** not done (the user declined unplugging; it also needs heat).

- [ ] **Closes:** ksk-ps5w (range rules).
- **Needs:** 51, 52; heaters connected; printer cold.
- **Do:** `$M "heat hotend 60; sleep 10; temps"`, then pull the TH0 plug
  while it heats; recover (`recover`), plug it back. Repeat shorting the
  TH0 pins with a jumper wire (sensor short) at a 60 °C target.
- **Expected:** within 0.5 s of the unplug the machine faults with
  `SensorRange` (or `SensorJump` when the edge fell mid-report) on
  `Heater(1)`, the HE0 LED goes dark and stays dark; `recover` clears it
  only with the sensor back in place (else it faults again within 0.25
  s). The bed is turned off too (every heater off on any fault).

## 54. Heater deadline: kill the host while heating

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

**Result 2026-12-02 (hardware session, SKR in the Ender 3, main 179354fd, `configs/printers/ender3-heat-hwtest.kdl` with the watchdog on, build hash 0x4d890e3285aaca69):** partly done, `kill -KILL` only, at a 200 °C hold instead of 80 °C, judged by the thermistor (the board LEDs are not visible). A new bring-up 0.36 s after the kill already reported `device main held fault HostLost (System, StopMotion, detail 0) from a previous session; cleared` (the killed process closed the USB port, which ends the session at once), then target 0, duty 0 %, and the hotend fell 196.5, 196.6, 194.8, 191.5, 186.8 °C over 15 s. Not measured: the 2 s command deadline itself (the port close came first), the time from kill to heater off, the USB-pull variant.

- [ ] **Closes:** ksk-ps5w (deadline).
- **Needs:** 52.
- **Do:** `$M "heat hotend 80; wait hotend; sleep 600"` and, while it holds
  80 °C, `kill -KILL` the CLI from a second terminal; watch the HE0 LED
  and a stopwatch. Repeat with the USB cable pulled instead.
- **Expected:** the LED goes dark at most 2.25 s after the kill (the last
  command's deadline is 2 s after the report it answered; USB pull: at
  once, the session ends), well before the 5 s host-loss timeout; the
  next bring-up reports the latched `HostLost` fault and clears it.

## 55. First heat-up with a hand on the power switch

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

**Result 2026-12-02 (hardware session, SKR in the Ender 3, main 179354fd, `configs/printers/ender3-heat-hwtest.kdl` with the watchdog on, build hash 0x4d890e3285aaca69):** no fault. Hotend to 200 °C: about 100 s from a start near 40 °C (10 s samples: 52.5, 80.5, 105.7, 128.5, 149.6, 169.0, 187.5, 197.5 °C; a dip to 196.9 °C at full power was the user's contact thermometer touching the block); 5 min hold on bang-bang (hysteresis 2), 20 s samples: 196.5..201.1 °C (0.5 °C below the expected +-3 on the cold side); the heat-break fan (FAN0) forced on by the device above 50 °C, running (user); off at target 0. The contact thermometer's reading was not recorded. Bed to 60 °C: 27.9 -> 61.4 °C in 2 min 15 s; about 2.5 min hold (hysteresis 1), 15 s samples: 59.0..61.4 °C; off at target 0.

- [ ] **Closes:** ksk-ps5w (first heat).
- **Needs:** 51-54.
- **Do:** `$M "heat hotend 200; wait hotend; temps; sleep 60; temps; heat hotend 0"`
  watching the temperature with an independent thermometer (thermocouple
  on the block) if available; then the bed to 60 °C the same way.
- **Expected:** the hotend reaches 200 °C in about 1.5-3 min (stock 40 W
  cartridge), holds within ± 3 °C on bang-bang (± 2 °C hysteresis plus
  overshoot), the independent thermometer agrees within ± 5 °C (the
  3950 beta model is approximate at 200 °C); the heat-sink fan comes on
  above 50 °C. Bed: 60 °C in a few minutes. Any reading that does not
  rise within the first 20 s at full power: the host faults ("not
  heating"); switch off and check the wiring.

## 56. Runaway check by detaching the sensor at low temperature

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** ksk-ps5w (runaway rules).
- **Needs:** 55. The hotend thermistor can be pulled out of its block
  (most Ender hotends: a screw clamp).
- **Do:** with the printer cold, pull the thermistor out of the block
  (leave it wired, in air) and run `$M "heat hotend 120"`.
- **Expected:** "not heating" host fault after about 20 s (the reading
  does not rise 2 °C at full power), heater off; with the host rule
  disabled for the test (`runaway { heating-window 600 }` in a copy of the
  config) the device's own rule faults `HeatingStalled` at 30 s
  (`device-window`). The block must not exceed about 150 °C during the
  test (stop it with the switch otherwise).

## 57. Max-temp shutdown

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** ksk-ps5w (hot limit).
- **Do:** in a copy of the config set the hotend `max-temp 100` and run
  `$M "heat hotend 94"`; then raise the block temperature past 100 °C
  with a hot-air tool (target 0) or set `max-temp 60` and recover while it
  is at 94 °C (the configuration is applied at bring-up; a lower limit is
  always accepted).
- **Expected:** `OverTemp` on `Heater(1)` at 100 °C ± 1, heaters off. The
  power cut-off hook does nothing yet (no PS-ON binding: bean ksk-jlm3).

## 58. ADC sampling does not disturb the motion tick

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** ksk-ps5w (timing).
- **Do:** with both heaters holding temperature, run the square program
  (`kiseki-cli --config configs/printers/ender3-skr-mini.kdl gcode configs/printers/square.gcode`)
  and read the RTT log line `motion tick max cost`.
- **Expected:** the max cost stays below the 400-tick period and within
  about 10 % of the value without heaters (the thermal work in the
  interrupt is a few comparisons per tick plus 2 ADC loads every 15.6 ms).

## 59. Calibration and the model controller

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** ksk-ps5w (model controller).
- **Do:** cold printer: `$M "calibrate hotend 220 part"` (about 4 min);
  copy the printed `control "model" { ... }` into the hotend heater,
  then `$M "heat hotend 210; wait hotend; sleep 120; fan part 1; sleep 120; temps"`.
- **Expected:** calibration ends with gain, time constant, dead time and
  fan loss of plausible size (gain 400-900 °C, time constant 100-400 s,
  dead time 1-10 s); with the model controller the overshoot is below 2 °C
  and the hold within ± 1 °C; switching the part fan on dips less than
  2 °C. Record the numbers here.

## 60. Heater-linked fan and panic state

**Image:** the heat-sink fan part runs the config's image (`cargo build-fw configs/printers/ender3-skr-mini.kdl --device main`). The `panic-test` and `watchdog-test` images are built from the same config with `--features panic-test` / `--features watchdog-test`; cargo features are part of the build hash, so a config refuses them unless `kiseki-cli` is given `--allow-firmware-mismatch` (Common setup), which is how these runs go.

- [ ] **Closes:** ksk-ps5w (fans, panic).
- **Do:** heat the hotend to 60 °C, then target 0 and watch the
  heat-sink fan; flash a `panic-test` build and enable a heater before the
  panic (fw README) and check the heater LED.
- **Expected:** the heat-sink fan runs while the hotend is above 50 °C,
  whatever is commanded, and stops below; after the panic every heater
  and fan output is inactive (LEDs dark). Repeat with the
  `watchdog-test` image (#44, built with `--config-node 'firmware { watchdog #true }'`; without the
  IWDG the image refuses to heat) while a heater holds 60 °C: through the IWDG
  reset and after it the heater LED stays dark (pins inactive from init,
  heater unconfigured).

## 61. Heater gate levels through reset and before init

- [ ] **Closes:** ksk-ps5w (reset window).
- **Needs:** #52. Multimeter or scope on the HE0 and HB MOSFET gates (or
  the output terminals), 24 V on.
- **Do:** first with the heaters DISCONNECTED: hold the reset button,
  measure both gates/terminals; release; power-cycle and measure during
  the first second. Flash an image with a deliberately dead HSE path if
  available (else skip): it hangs in `embassy_stm32::init`; measure. Then
  connect the heater cartridge and repeat the reset-held measurement only
  (hand on the power switch).
- **Expected:** gates low (heater off) while reset is held (the board's
  gate pull-downs hold them: the pins are hi-Z then), during boot and in
  the init hang (the firmware drives them inactive before init). Any gate
  high during reset: the board has no pull-down; do not leave a heater
  connected to it unattended (record it in the board file).
- **Also measure:** the time from reset release to the gates being driven
  (scope: NRST and a `SAFE_LEVELS` pin with a pull-up for the test, or a
  spare GPIO toggled by `safe_outputs_early`). Estimate: ~2.6 ms at the
  16 MHz reset clock (cortex-m-rt copies `.data` and zeroes `.bss` before
  `main`); record the measured value in `docs/thermal.md`.


## Continuous motion (62-65)

## 62. First continuous multi-move run on real steppers

**Image:** the image of the config each step runs: `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` for `ender3-hwtest.kdl`, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` for `ender3-skr-mini.kdl`; the two derive different options, so reflash when you switch (Common setup).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** a 40 mm XY square at F1200 from G-code lines fed into one `machine` session (`configs/printers/hwtest-xy-square.gcode`, no Z, no E): ends at X117 Y117, no fault, quiet, no skipping (user). Not the 200-move zig-zag; no analyser.

- [ ] **Closes:** continuous streaming (print-time queue) on hardware.
- **Needs:** tests 36-39 (homing, direction), the toolhead **off the bed**:
  home, then `G1 Z30` so nothing can touch; hand near the power switch.
- **Do:** `kiseki-cli --config configs/printers/ender3-skr-mini.kdl gcode configs/printers/square.gcode`,
  then a file of 200 short moves (`G1 X..` zig-zag with 0.5 mm steps at
  F3000, generated like `configs/printers/test-print.gcode` without E words) and
  `machine "status"` afterwards.
- **Expected:** no pause between moves (one run), no fault, `status`
  Ready, position equal to the last target; the CLI's motion line reports
  1 run and 0 stops for collinear moves. Listen for stalls at the zig-zag
  corners (5 mm/s square-corner speed). Measure, if a logic analyser is at
  hand, the STEP gap at a junction: none. Repeat with `--no-rt` off/on and
  report any `QueueUnderrun` (host too slow: the device queue holds only a
  few ms of short moves).

## 63. Extruder direction and steps per mm, cold, filament unloaded

**Image:** the config's image, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** not done: filament loaded and the hotend cold (no heat in the session). With no heater configured the machine refuses every E move (cold-extrusion guard); the low-level `kiseki-cli move 3` bypasses it.

**Result 2026-12-02 (hardware session, SKR in the Ender 3, main 179354fd, `configs/printers/ender3-heat-hwtest.kdl` with the watchdog on, build hash 0x4d890e3285aaca69):** done hot (200 °C, guard on) instead of cold; the Bowden extruder was empty for the direction and turn-count part. `invert-direction #false`: `G1 E10 F120` and `G1 E30 F120` retracted (user); flipped to `#true` in `ender3-hwtest.kdl`: `G1 E30 F120` feeds. `G1 E100 F300`: just under 3 gear turns, 1/16 to 1/8 turn under (expected 2.99 at rotation distance 33.5). With filament loaded and marked, `G1 E100 F120`: exactly 100 mm between the marks (user): rotation distance 33.5 confirmed. The Ender 3 only; the EBB36 example is not covered.

- [ ] **Closes:** E direction and `rotation-distance` of both example
  printers.
- **Needs:** **filament fully unloaded** (pulled out of the extruder and
  hotend; nothing in the gears), hotend cold, so the cold-extrusion guard (170 °C) must be off:
  temporarily set `allow-cold-extrusion #true` in `extruder` and remove it
  afterwards. Do
  not do this with filament in a cold hotend: the extruder would grind it
  or jam the nozzle.
- **Do:** put a paint mark on the extruder gear or the motor shaft (or the
  knob of a direct-drive extruder); `machine "home; G1 Z30"`, then G-code
  `M83` and `G1 E10 F120`: watch the gear's direction. Then `G1 E100 F300`
  and count the motor's turns: expected `100 / rotation-distance` turns of
  the gear the config describes (the Ender 3 example: 2.9 gear turns; the
  EBB36 example: 17.5 motor turns, gear ratio included in rotation-distance).
- **Expected:** the gear turns in the feed direction (into the hotend) for
  positive E; turn count within a quarter turn. Wrong direction: flip
  `invert-direction`; wrong count: `rotation-distance x counted/expected`.
  Final steps/mm with filament (marked 120 mm above the extruder, extrude
  100 mm, measure the rest) with the hotend at 200 °C (`M109 S200` first,
  guard back on).

## 64. Corner test

- [ ] **Closes:** cornering model and the default `square-corner-velocity`.
- **Needs:** test 62, toolhead off the bed.
- **Do:** a square of 50 mm sides at F12000 (200 mm/s) ten times in a
  row, then the same with `--stop-at-corners`; then with
  `square-corner-velocity 10` and 2 in a temporary config.
- **Expected:** no lost steps (home again afterwards: the homing
  reference must agree within one full step), audibly faster with
  lookahead; corners sharper and louder with higher values. Record the
  highest value without visible frame shake; it is a machine fact for the
  config.

## 65. First heated print with continuous motion

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** thermal control during queued runs and print-time
  thermal G-code on hardware.
- **Needs:** #55 (first heat-up), #59 if the model controller is used, #62
  and #63 (with filament, guard on), bed levelled, hand on the power
  switch, never unattended.
- **Do:** `kiseki-cli --config configs/printers/ender3-skr-mini.kdl gcode
  configs/printers/test-print.gcode` (heated: bed 60 °C, hotend 205 °C, part fan
  off/half/full on layers 0/1/2, cool-down); watch the summary lines at
  the end. Repeat on the CoreXY with the EBB36 (hotend and extruder on CAN).
- **Expected:** extrusion refused before M109 has heated the hotend (try
  `G1 E1` on a cold machine first: "below `min-extrude-temp`"); no pause
  between moves, no fault, `least queued motion` at or above 100 ms on
  every device; the summary's `heater hotend: held 205.0 °C within ...`
  within ± 4 °C (bang-bang, hysteresis 2) and the bed within ± 3 °C; the
  part fan changes at the layer starts, not when the file is read (the CLI
  reads ahead); heaters off and the fan stopped after the last move. Pull
  the hotend thermistor plug mid-print once (second run, a few layers in):
  the machine faults (`SensorRange`), heater LED dark at once, motion
  stops, the fan keeps running.

## 66. First print job through `print`

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** the job runner (bean ksk-gbpb) on hardware.
- **Needs:** #65, never unattended, hand on the power switch.
- **Do:** `kiseki-cli --config configs/printers/ender3-skr-mini.kdl print
  configs/printers/test-print.gcode` on a terminal; watch the progress line; then
  run it with output piped (`| cat`): plain lines every 10 s.
- **Expected:** the line advances with the motion (executed view, at most
  25 lines behind), layer and Z match the print, the estimate settles after
  the first layer; at the end `job done`, heaters and part fan off, exit
  code 0, motors still enabled (they release at the host-loss timeout).

## 67. Pause, resume and cancel on hardware

- [ ] **Closes:** job pause/resume/cancel on hardware.
- **Needs:** #66.
- **Do:** during a print press `p`; wait 30 s; `r`. Second print: `c`
  mid-layer. Third: `p` during the M109 wait, then `r`.
- **Expected:** pause stops at rest within about 3 s (2 s planned ahead
  + horizon + pending + the move under way; `p` then `c` before it is at
  rest cancels at once; `p` then `r` before it is at rest keeps printing), no lost steps (the
  resumed layer lines up with the one before), heaters hold their targets
  while paused; resume continues seamlessly; cancel stops within a fraction
  of a second without a jolt, heaters and fan off, machine Ready and
  homed, motors enabled; pause in M109 keeps heating, resume completes the
  wait.

## 68. Ctrl-C on a real serial link

- [ ] **Closes:** CLI signal handling on hardware (user decision
  2026-11-27: motors kept enabled).
- **Needs:** #66.
- **Do:** Ctrl-C once during a `print`; second print: Ctrl-C twice;
  then Ctrl-C during `machine "home"` (outside a job).
- **Expected:** once: clean cancel as in #67, exit 130. Twice: immediate
  halt (fault path), heaters off, exit 130, motors stay energised until the
  device host-loss timeout (default 5 s) releases them. Outside a job: same
  as twice.

## Step rate (69-73)

Claims of the parallel step slots (`docs/motion.md` "Step output",
ksk-puy1). Every number below is a cycle-count estimate, not measured.

## 69. Step slot timing at the limit, one motor

- [ ] **Closes:** slot length and pulse widths of the parallel step slots.
- **Equipment:** logic analyser on X STEP PB13 and X DIR PB12 (>= 24 MS/s;
  50 MS/s or more is better for the widths). No motor needed (VM on for
  `driver setup`).
- **Do:** on the sweep bench image of #73 (`--set burst-limit=25`,
  drivers held off: the analyser sees the STEP and DIR pins all the same),
  `$CLI --serial $DEV bench stream --profile c --steps 25 --seconds 2`
  (motors 0-3 at 25 steps per tick, reversing every 400 ticks; it may end
  in `Late`, which does not matter here), capturing X STEP and DIR (a
  plain bench image, limit 25, streams the same; the sweep image just
  carries its own build hash).
- **Expected:** 25 pulses per burst (one burst per 50 us tick until a
  fault); STEP high >= 250 ns (analyser on 2026-11-30: 417-542 ns), low
  >= 250 ns, slot about 1.1 us (record it: it is `G0_BURST_COST.slot`, 8
  device ticks per us, cross-check with #73's refit); DIR changes >= 250 ns
  before the first STEP edge after a reversal and >= 250 ns after the
  last edge before it.

## 70. Four motors stepping in parallel slots

- [ ] **Closes:** "any number of motors at once" for the parallel slots.
- **Equipment:** logic analyser on all four STEP pins (PB13, PB10, PB0,
  PB3).
- **Do:** on #73's sweep bench image (`--set burst-limit=25`),
  `$CLI --serial $DEV bench stream --profile c --steps 5 --seconds 2`
  (motors 0-3 at 5 steps per tick together). Pin timing only: whether the
  tick fits is #73's sweep, not this test (it may end in `Late`).
- **Expected:** every motor gets exactly its count per tick (rising edges
  per 50 us), pulses of all motors start together in each slot; the
  stream's position check bit-exact if it ends without a fault. Counts
  that differ per motor (a motor's pulses stop after its count, the run
  bookkeeping `G0_BURST_COST.run`) are not covered by the bench profiles
  (all motors of a profile c run have the same count): record that as
  untested.

## 71. Step evenness and motor noise at high rates

- [ ] **Closes:** whether the clumped steps (25 in about 30 us, then a
  gap, every 50 us) are acceptable for noise and torque.
- **Equipment:** a motor on X, 12/24 V, ears; optionally a microphone.
- **Do:** run X at 100, 250 and 500 k steps/s (e.g. 1/64 or 1/256
  microsteps to reach them at safe speeds), StealthChop and SpreadCycle.
- **Also:** the TMC2209 datasheet maximum step frequency (about 6 MHz) is
  not approached (bursts at about 0.8..1.3 MHz); what is unverified is
  MicroPlyer and the motor with 25 steps bunched in 30 us then a pause.
- **Expected:** record noise and any lost steps (home again: within one
  full step). If clumping is audible or costs torque, raise the priority of
  the even-spacing beans (second interrupt or timer/DMA pulse trains).

## 72. Tick overrun faults safely

- [ ] **Closes:** PROPOSED decision "motion tick overrun is a StopMotion
  fault".
- **Equipment:** debug probe.
- **Do:** add a test build that busy-waits 60 us in the tick (once, then
  on every tick) and start a stream on a motor.
- **Expected:** one overrunning tick does not fault (count rises in the
  log line); `Late` `StopMotion` from `System` only after 3 consecutive
  overruns, detail > 400 (cost in device ticks); motion stops, drivers
  stay enabled, USB still answers; no fault while idle.

## 73. Burst step limit on the SKR: sweep, refit, CPU headroom

**RUN 2026-11-30 at 20 kHz (bench agent; SKR Mini E3 V3.0, main
bb278356, drivers held off; raw data outside the repo in the bench
checkpoint `bench73/`).** Images: plain bench (A), sweep bench with
`--set burst-limit=25` (B), `tick-profile` (P). Every FAIL below was a
guard trip (`System/TickOverrun`, Shutdown); a trip ended the sweep, so
series 2-5 ran with a scratch copy of the CLI that ran one series each
(the per-series selector `--series` now exists), after a reset each; the
built-in retry never ran, so each failing count ran once.

| motors (steady, every tick) | highest clean pass | steps/s per motor | first failure | typ-max at the last pass (of 400) |
|---|---|---|---|---|
| 1 | 14 | 280 000 | 15 (guard, detail 351) | 344 |
| 2 | 7 | 140 000 | 8 (typ 339) | 327 |
| 3 | 2 | 40 000 | 3 (typ 330) | 333 |
| 4 | none | - | 1 (guard, last tick 367) | - |
| 4 reversing | none | - | 1 (guard, last tick 363) | - |

Image A `--profile all`: a, b (print mix, 4 motors, typical 289), d pass
bit-exact; c at 4 x 25 latched `Late` (detail 996). **Refit** (device
ticks): `slot` 8.0 (slope over N: one motor 8.08, two 7.71-8.04),
`motor + plan` 41.9 (slope over k), `other + emit` 190.1 (intercept);
with `plan` 9 kept and profile a's 143: `other` 110, `motor` 33, `emit`
80; `run` not separable, `dir` not measured. These are now the MEASURED
terms of `step::G0_BURST_COST`. **Idle tick (image P, nothing
streaming):** steady state max 255-257 of 400 in every 10 s window after
the first, from the thermal chore (186; fast path 59); the first 10 s
window after a reset peaks at 393-400 once (both boots), from the M-core
intake phase (`m-intake` 250-251 against 18 later; fast path 289-292,
host watch 118); not explained (bean ksk-t4b7). Not done: the reversing
and steady 4-motor series above N = 1, any retry, `dir`, the 30 s
thread-mode headroom loop, the catch-up capture. **Consequence:** the
user decided (2026-11-30) to run the G0 burst motion tick at 10 kHz;
the confirmation at 10 kHz is #186.

- [x] **Closes (run at 20 kHz, superseded by #186):** the OPEN burst G0 limit (decisions "Burst G0 limit: OPEN
  pending hardware test #73", ksk-afus). The advertised limit is 25 on
  every G0 board, KNOWN TOO HIGH for several motors stepping together (four
  at 25 latch `System/Late`, #164); the real limit is to be set from this
  test. `step::G0_BURST_COST` (labels and sources in `docs/motion.md`
  "Burst cost model") is an UNVALIDATED model whose terms are FITTED or
  ESTIMATED; this sweep measures them. **No bench run has ever stepped two
  or more motors in every tick** (profiles a, b, d step on a minority of
  ticks; profile c at 4 x 25 faulted at once), so every multi-motor
  prediction below is untested.
- **Equipment:** SKR Mini E3 V3.0 on USB, drivers held off by the bench
  image (no motor driven, no VM needed). Bench images only.
- **Pass (each sweep run, `bench stream` prints the verdict):** what the
  firmware itself treats as a failure: no fault (`Late` is three
  overrunning ticks in a row), final positions bit-exact, `motion ticks
  lost` 0, overrun guard not tripped, and the typical tick (highest
  running mean of the samples) <= 350 (7/8 of 400). The longest tick and
  the count of ticks over the period are DATA, not a failure: single long
  ticks (segment starts, the thermal chore at up to 194, USB) are expected
  and tolerated by the firmware.
- **Do** (in `fw/` of the commit under test; `$CLI` =
  `target/release/kiseki-cli` of the same commit,
  `cargo build --release -p kiseki-cli`, run from the repo root because
  profiles b and d read `configs/printers/...`):

  ```sh
  # (1) plain bench image (the build's own limit 25; normal build hash)
  CARGO_TARGET_DIR=target-burst cargo build-fw btt-skr-mini-e3-v3.0 --board --features bench-stream
  # (2) sweep bench image advertising 25 (own build hash: no printer config brings it up)
  CARGO_TARGET_DIR=target-burstsweep cargo build-fw btt-skr-mini-e3-v3.0 --board --set burst-limit=25 --features bench-stream
  # flash (2) first; this is the sweep:
  $CLI --serial $DEV identify                           # max_steps_per_tick 25, bench true
  $CLI --serial $DEV bench stream --profile s --seconds 10 | tee sweep.txt
  # while the sweep streams its last passing series (or profile c --steps <PASS>), in a second shell for 30 s:
  #   for i in $(seq 300); do $CLI --serial $DEV identify >/dev/null || echo FAIL; done
  #   (thread-mode headroom: every request answered, no FAIL; then the stream's verdict as above)
  # flash (1), the regression runs (profile c at 25 is expected to end in Late until the limit is set):
  $CLI --serial $DEV bench stream --profile all --seconds 20
  ```

  The sweep runs five series, each from 1 (or `--from N`) up to 25: steady
  stepping (exactly N steps every tick, one direction, a segment start
  every second) on 1, 2, 3 and 4 motors, then profile c (4 motors reversing
  together every 400 ticks). A failed count is run again once; a second
  failure ends its series only once two step counts have run (a slope
  needs two), the fault is cleared. A tripped guard (`TickOverrun`,
  Shutdown) ends the sweep: power-cycle the board (or reset it with the
  probe) and rerun with `--from` past the failed count only if a later
  series still matters. The end of the output: a table (`sweep table ...`,
  one row per run: kind, motors, N, PASS / FAIL / PASS-RETRY / FAIL-RETRY,
  typical highest and median, fast-path typical, longest tick, ticks over
  the period, longest entry lateness) and one `sweep result:` line per
  series: `highest clean pass N` (every run at N and below passed first
  time) and, separately, `passed on retry only (failed first,
  intermittent): ...`. A count that failed once and passed on retry is NOT
  a clean pass: report both numbers.
- **Predictions of the model** (an unvalidated estimate; wording is a
  prediction, not an acceptance figure; device ticks, single tick, budget
  350): steady 1 motor passes up to 6 (344), fails at 7 (357); steady 2
  motors passes at 1 (341) and fails at 2 (387); steady 3 motors at 1: 400,
  fail; steady 4 motors at 1: 459, fail (over the 400-tick period); the
  reversing 4-motor series like steady 4. The model leans pessimistic (the
  fitted `motor` already holds part of `emit`, margin on top: four motors at
  one step without both about 424), so a pass where it predicts a fail
  means it is too high, not that the board is safe at 25.
- **What the sweep must show to settle the model:** (a) **steady 4 motors
  at N = 1** (and steady 3 at N = 1, 2): a PASS means the model is
  pessimistic and a limit above 1 may exist (the series gives it); a FAIL
  means the SKR cannot step four motors in every tick at any per-motor
  limit, and the limit is no protection (remedies below). (b) At least two
  step counts per series, so each slope can be refit: `slot` from the N
  slope, `motor + plan` from the k slope over 1, 2, 3, 4, `other + emit`
  from the intercept. (c) The steady 1-motor series' first failing N,
  against the predicted 7. (d) Whether the typical tick of the steady
  series rises linearly in N (the model is linear in `n * slot`).
- **Refit** (device ticks; `T(k, N)` = `typ-max` of the steady row with k
  motors at N; every N run, passing or failing: a failed run still reports
  its tick figures):
  1. `slot` = slope of `T(k, N)` over N (least squares over the N of each
     k; they should agree across k).
  2. `motor + plan` = slope of `T(k, N) - N * slot` over k (k = 1, 2, 3, 4).
  3. `other + emit` = intercept of the same (k -> 0). Split with profile a
     of image (1) (one motor, an `emit` on 5 % of ticks): `other + motor`
     = profile a's highest typical (140 on 2026-11-30); keep `plan` 9
     unless the table says otherwise, so `motor` = (2.) - 9 and `emit` =
     (3.) - `other`.
  4. `dir`: `tick-max` of the reversing row minus `tick-max` of the
     steady 4-motor row at the same N (an upper bound: it also holds the
     reversal's segment starts).
  5. `run` stays ESTIMATE (all motors of a sweep run have the same
     count); catch-up stays modelled (the bench image cannot force a
     catch-up tick, bean ksk-e9cn; see "Catch-up burst" below).
  6. Enter the values in `G0_BURST_COST` with labels FITTED (slot,
     motor + plan, other + emit, dir), set `margin_pct` for what is still
     estimated, and compare `G0_BURST_COST.limit(4)` and `.limit(1)` with
     the highest clean pass of the reversing 4-motor and steady 1-motor
     series. The advertised limit is then a user-visible choice (PROPOSED,
     decisions row): the highest clean pass per motor count, or a remedy
     below.
- **If steady 4 motors fails at N = 1** the SKR cannot stream four motors
  that step every tick, whatever the per-motor limit; candidate remedies,
  none chosen: a lower burst tick rate on the G0; a cheaper `emit` (bean
  ksk-l9ro); a total per-tick step budget over the motors (needs a wire
  change, bean ksk-ga4u); keep a per-motor limit and accept the `Late`
  fault for sustained four-motor stepping.
- **Output to keep:** the whole of `sweep.txt` (every run's report, the
  verdict lines, the table, the result lines), the two `identify`
  outputs, any `fault:` line, and the exact image paths and
  the `burst-limit` used.
- **Earlier text of this test** (before ksk-afus): pass was "worst-case
  motion-interrupt time at 4 motors x 25 <= 40 us", which the bench of
  2026-11-30 showed cannot hold (#164); the headroom part is the second
  shell above.

### 73, catch-up burst (merged samples of a late tick; `step::StepBuffer`)

- [ ] **Closes:** the `impl` row "Burst `step` merges ..." (decisions): in
  a catch-up tick (an entry a whole period late or more) a motor's two
  samples in the same direction leave as ONE burst; not on hardware.
- **Equipment:** logic analyser on X STEP PB13, X DIR PB12 (and another
  motor's STEP/DIR), >= 24 MS/s. The sweep bench image (2) of #73.
- **Do:** a catch-up tick cannot be provoked deterministically on a bench
  image (no stall hook; bean ksk-e9cn). It occurs when one tick runs a
  whole period over: with the analyser armed on the first STEP edge, run
  `$CLI --serial $DEV bench stream --profile c --steps 25 --seconds 2`
  on image (2) (four motors at 25: the stream ends in `Late` after three
  overrunning ticks; a fault `detail` above 800 device ticks means a tick
  ran a whole period over, so the next one was a catch-up tick). Repeat
  until a capture holds one (it is chance); a run without one shows
  nothing and is not a result.
- **Expected:** in the late tick's burst each motor's pulse count equals
  the sum of its two samples (up to 50 at 25 per sample), in one run of
  slots after one DIR setup, not two bursts separated by a DIR/`emit`
  setup; every motor's total over the capture equals the stream's step
  count; STEP high and low times as in #69. A reversal between a motor's
  two samples shows two bursts (DIR change between them) as before.

## 74. Octopus V1.1: board facts before first power-up

- [ ] **Closes:** UNVERIFIED items of `configs/boards/btt-octopus-v1.1*.board.kdl`
  (bean ksk-ehqh).
- **Equipment:** magnifier, multimeter, board unpowered (then 24 V on the
  main input only, no loads).
- **Do:** read the MCU marking (pick the variant file: f446/f429/f407/h723)
  and the crystal Y1 marking (12 MHz assumed; unverified for the H723
  build). Measure PB7 to 3.3 V and to GND (R190/R51 fitted?). With the
  stock firmware erased or the board in DFU (all pins hi-Z), measure each
  heater (BED-OUT, HE0..HE3) and fan (FAN0..FAN5) output: off. Note the
  bootloader the board shipped with (SD card: does a 32 KiB / 128 KiB
  offset image boot?). With the board unpowered by main input and the
  MCU in reset/DFU (pins hi-Z), power the logic and measure the EN pin of
  every driver socket to 3.3 V and GND: especially MOTOR3's EN (PA0),
  where R188 (10K pull-up place) is marked NC on sheet 5 and R5 (sheet 1)
  is the only pull-up. Also measure R51/R190 and R189 (PB6) fitted or not,
  read the BL TOUCH header against the schematic order (1 PB7, 2 GND,
  3 PB6, 4 5V, 5 GND), and the CD4504B heater-gate output level with a
  gate input driven high (non-inverting assumed).
- **Expected:** every socket EN reads about 3.3 V at reset, MOTOR3
  included (an unfitted/floating line means a module in MOTOR3 can enable
  at reset: stop and fit a pull-up); chip and crystal match the chosen
  file; BL TOUCH order as listed; chip and crystal match the chosen file; PB7 floats (no
  external pull); every output off with its gate pin undriven (gate
  pull-downs per schematic). Then, with Kiseki firmware once it exists,
  driving each gate high turns its output on (active-high).

## CAN toolhead: EBB36 CAN V1.2 (75-89)

Firmware: `cargo build-fw btt-ebb36-v1.2 --board`
(CAN, 1 Mbit/s, Katapult at `0x2000`; `--config-node 'bootloader "none"'` for an
image flashed over ROM DFU at `0x0800_0000`); `--config-node 'link "usb"'` for the USB-C bench image;
`--config-node 'firmware { status-pin "PB9" }'` keeps SWD/RTT usable (the board LED is on SWDIO).
Host: a USB-CAN adapter (or CAN bridge mainboard) as `can0`, set up as in
`fw/README.md` "CAN link"; `kiseki-cli` built with `--features socketcan`;
`candump -e can0` in a second terminal. Beans: blt-1x5e, ksk-11xe.

## 75. EBB36: flash over ROM DFU, boot on USB-C

- [ ] **Closes:** the flashing instructions in `fw/README.md`; board facts
  (crystal 8 MHz, LED on PA13).
- **Do:** heater and fans disconnected. Enter ROM DFU (BOOT held while
  plugging USB-C), flash the `--config-node 'link "usb"' --config-node 'bootloader "none"'`
  image with the `dfu-util` command from `fw/README.md`; then
  `kiseki-cli devices --usb` and `identify`. Repeat with the CAN image.
  If BOOT is ignored (the application starts instead of DFU): read the
  option bytes with STM32CubeProgrammer over SWD; on the G0 the BOOT0 pin
  counts only with nBOOT_SEL = 0. Record the observed nBOOT_SEL / nBOOT0
  values as a board fact.
- **Expected:** `0483:df11` appears in DFU; after `:leave` the status LED
  slow-blinks; the USB image enumerates and identifies with board
  `btt-ebb36-v1.2`; with the CAN image the LED also slow-blinks (no node
  id) and nothing is sent on the bus (candump silent).

## 76. First CAN identify

- [ ] **Closes:** blt-1x5e "Firmware CAN link" (first frames).
- **Do:** EBB36 alone on the bus with the adapter, 120R jumper on the
  EBB36 and termination at the adapter. `kiseki-cli devices --can can0`,
  then `devices --can can0 --reset` and a printer config with only the
  toolhead (`machine status`).
- **Expected:** the passive scan lists the board (id, board hash, firmware,
  node `-`); candump shows replies on 0x7D0..0x7DF, 0x740 and 0x7E2 only;
  after bring-up the node id is listed and node traffic runs on
  0x100/0x101; `ip -details -statistics link show can0`: ERROR-ACTIVE, no
  bus errors. The boot log (RTT build) shows the bit timing line and the
  nonce.

## 77. Bit timing on the analyser (1 M, 500 k, 250 k)

- [ ] **Closes:** the bit-timing claims (`kiseki_fw_support::can_timing`).
- **Equipment:** logic analyser on the transceiver RXD/TXD (PB0/PB1) or a
  scope on CANH/CANL.
- **Do:** builds with `--config-node 'link "can" interface="can0" id="<id>" bitrate=1000000'`, `500000`, `250000`
  (interface set to match: `ip link set can0 type can bitrate 1000000
  sample-point 0.75`, `0.875` for 500 k and 250 k), a passive scan each.
  Record the adapter's actual timing from `ip -details link show can0`
  (`sample-point`, `tq`, `prop-seg`, `phase-seg1/2`, `sjw`) next to the
  firmware's boot log line.
- **Expected:** the firmware samples at 75 % (1 M) / 87.5 % (500 k,
  250 k), the adapter at the same point (within one quantum; a mismatch:
  record it, set the adapter explicitly); bit time 1.000 / 2.000 / 4.000 us within the crystal
  tolerance; the analyser's CAN decoder decodes every frame with no
  errors; a mismatched interface rate gives error frames and no answers
  (the firmware does not autobaud).

## 78. Discovery with two boards

- [ ] **Closes:** with #50 (run #50 with two EBB36 or an EBB36 plus
  another CAN device).
- **Expected:** as #50; additionally each board logs its node id on
  assignment.

## 79. Nonce quality and twin detection

- [ ] **Closes:** the entropy claim in `fw/kiseki-fw-stm32/src/entropy.rs`.
- **Do:** RTT build; power-cycle each of two boards 20 times (cold and
  warm), note `CAN nonce` and `LSI captures` from the boot log.
- **Expected:** `LSI captures 64` (the TIM16 LSI routing works); all 40
  nonces distinct; no visible pattern between cold boots. Twin detection
  itself needs two parts with the same UID (clones); if such boards are
  ever on hand, bring-up must report the duplicate key.

## 80. Bus-off and recovery

- [ ] **Closes:** bus-off policy (`can_link.rs`).
- **Do:** with a session running (motors idle, heaters off), short CANH
  to CANL for about 1 s while the device sends (it must be transmitting:
  the short makes the bus recessive, so its own frames give bit errors and
  TEC climbs to bus-off; a silent device never goes bus-off), then remove
  the short.
- **Expected:** the log shows `CAN bus-off ... recovering automatically`,
  then error active; the device answers again without a reset; the host
  sees a supervision fault or recovers; nothing on the toolhead turns on.

## 81. Unplugged CAN cable: heater off within the deadline

- [ ] **Closes:** the CAN link-loss safety argument (`docs/protocol.md`
  "CAN firmware duties").
- **Equipment:** heater replaced by a resistor or measure the HE0 gate
  (PB13) on the analyser; #52 done first.
- **Do:** heat at low duty over CAN (`M104` via the machine), then pull the
  CAN cable (and separately: kill the host process; stop the adapter with
  `ip link set can0 down`; and stop the host process with `kill -STOP`:
  the adapter stays up and keeps acknowledging, so the device sees a live
  bus with no traffic, a different case from no ACK; `kill -CONT`
  afterwards).
- **Expected:** HE0 off within the heater deadline (at most 2 s) in every
  case, and the host-loss fault (default 5 s) releases the driver; the
  device keeps running (no reset); after reconnecting, a new bring-up
  works.

## 82. Lone node: no CPU spin, no blocked tick

- [ ] **Closes:** transmit timeout behaviour.
- **Do:** EBB36 on a bus with no other node (adapter down or unplugged),
  RTT build, 10 minutes; also with a session that was running when the
  adapter disappeared (the device keeps sending until the timeout).
- **Expected:** `motion tick max cost` unchanged from the idle value, no
  watchdog reset, status LED pattern normal, `tx timeouts` counting at
  most 20 per second while it has something to send, error passive logged
  (TEC 128).

## 83. Error counters under load

- [ ] **Closes:** receive-overrun and throughput claims.
- **Do:** a print-like stream to the EBB36 extruder at the step-rate
  limit (#70) with full thermal reporting for 10 minutes (or `kiseki-cli
  move` loops at that rate), with `candump` running. Also the `motion tick
  max cost` line, which now also carries `max entry lateness` (the
  largest delay of the motion tick's entry versus its expected time, in
  8 MHz device ticks; the FDCAN interrupt drain runs in a critical section
  and can delay SysTick) and `longest Device::handle` (the longest
  critical section of the receive task). Run it once idle and once under
  the load, and record both.
- **Expected:** `rx lost 0` (hardware FIFO), `rx gaps 0` (64-frame RAM
  buffer, framing), `tx timeouts 0`, TEC/REC 0 in the 10 s log line;
  record frames per second from candump and the bus load; host-side no
  framing loss counted. This is the gate before any CAN print: an overrun
  on a node frame stops a print (`SequenceGap`). The motion tick max cost
  is about the USB build's, but `max entry lateness` is NOT expected to be
  zero under load: it is bounded by the FDCAN interrupt drain (estimated
  20..90 us = 160..720 device ticks, unmeasured). Record the real value;
  anything near the 50 us tick period under load means step jitter and is
  the case for bean ksk-03gf (own handler without a critical section).
  `longest Device::handle` must stay well under 141 us (1128 device
  ticks).

## 84. Clock sync quality over CAN

- [ ] **Closes:** clock service on CAN.
- **Do:** `machine status` with the toolhead for 10 minutes; note the
  clock offset/jitter the clock service reports; compare with the SKR on
  USB.
- **Expected:** jitter within the protocol's budget; no drift jumps.

## 85. Cross-device pin toggle sync (EBB36 vs SKR)

- [ ] **Closes:** blt-1x5e "Cross-device pin toggle sync".
- **Do:** EBB36 built with `--config-node 'firmware { spare-pins "I2C.3" }'` (PB3), SKR with
  `--config-node 'firmware { spare-pins "IO.1" }'`; schedule toggles at the same machine time on
  both (one host, both devices); analyser on both pins.
- **Expected:** edges within the clock-sync error bound (record it).

## 86. TMC2209 UART on PA15 (half duplex, swapped)

- [ ] **Closes:** the PA15 single-wire bus.
- **Do:** motor supply on, motor connected: `driver setup 0 --current
  0.4`, read GCONF, IFCNT and DRV_STATUS, a short `move`.
- **Expected:** setup succeeds (echo and CRC good), IFCNT increments by
  the number of writes, the motor turns; analyser on PA15 shows the
  request and the driver's reply on the one wire with clean edges (rise
  time well under a bit at 115200 with the internal pull-up; if not, an
  external pull-up is needed: record). Also measure the idle level and
  rise time with the driver powered: the TMC2209's PDN_UART pin has an
  internal pull-down (datasheet) that works against the MCU's ~40 kOhm
  pull-up (the board file states no external pull-up); record the idle
  voltage (must read high) and whether the line still rises in time.

## 87. EBB36 thermistor and heater

- [ ] **Closes:** thermal I/O on the EBB36.
- **Do:** #52 for HE0 first (heater disconnected). Thermistor TH0 at room
  temperature, then a short heat with the heater connected, over CAN.
- **Expected:** TH0 reads room temperature (PT1000 jumper off: 4.7K
  pull-up); heating follows the controller; all thermal faults behave as
  on the SKR (#52 and the thermal tests).

## 88. Katapult over CAN on the EBB36: enter from Kiseki

- [ ] **Closes:** "every board has Katapult" on the EBB36 (CAN entry;
  `docs/katapult-interface.md` CAN facts: G0B1 FDCAN support, transport-
  independent RAM request, bit rate).
- **Do:** install Katapult once over ROM DFU, built for STM32G0B1, CAN on
  PB0/PB1, 8 KiB application offset, 1 Mbit/s. Flash the Kiseki CAN image
  through it (it starts the application by itself when the application
  area was empty, so the first Kiseki image goes in with `flashtool.py -i
  can0 -q` / `-u <UUID>`). Then, Kiseki running with a heater on at low
  duty: `kiseki-cli --can can0 --id <ID> bootloader`; once with a motor
  stream running (must be refused).
- **Expected:** refused while moving (`MotorsMoving`); otherwise accepted,
  HE0 off before the reset (analyser on PB13), the device disappears from
  `kiseki-cli devices --can can0`, and `flashtool.py -i can0 -q` lists one
  Katapult node with a UUID. If Katapult never appears on CAN: check its
  build (CAN pins, bit rate) and record whether the README's "F-series
  only" CAN statement holds for the G0B1.

## 89. Reflash an EBB36 over CAN without touching it

**Image:** the config's image: `cargo build-fw configs/printers/ender3-eddy-hwtest.kdl --device main` for `ender3-eddy-hwtest.kdl`, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` for `ender3-hwtest.kdl` (reflash when you switch).

- [ ] **Closes:** the normal flashing path in `fw/README.md` ("Flash the
  EBB36").
- **Do:** with the toolhead mounted and only the CAN cable connected:
  build a new image (e.g. a changed `id=` in the `--config-node` link), `kiseki-cli
  bootloader` as in #88, `flashtool.py -i can0 -u <UUID> -f
  fw/kiseki-ebb36.bin`; then `kiseki-cli devices --can can0` and a
  bring-up. Also cut power during a flash once, then power up.
- **Expected:** the new image runs (new id listed, board hash unchanged),
  no button pressed, no USB cable; after the interrupted flash the board
  stays in Katapult (no valid application) and the flash can be repeated
  over CAN.

## Eddy-current Z probe: LDC1612 (90-105, 190-195)

In bring-up order (fix round renumbering; formerly 90-99 and 90a-90f).

**The user's wiring and image** (user-stated 2026-12-01): BTT Eddy coil
board (0x2A, own 12 MHz oscillator and 3.3 V regulator, **no I2C
pull-ups**) on EXP1: SCL pin 8 (PA9), SDA pin 6 (PA10), 5 V pin 1, GND
pin 2; the bus at 100 kHz on the STM32's internal pull-ups. Image:
`cargo build-fw configs/printers/ender3-eddy-hwtest.kdl --device main` (the
bus pins come from the config's `i2c-bus`; its 100 kHz and pull-ups are set at run time, ksk-i5di; by hand
`<board> --board --config-node 'i2c-bus "b" scl="main:EXP1.8" sda="main:EXP1.6"' --config-node 'eddy-probe "p" bus="b" {}'` without the config's `link id=` builds a different image, which the config
refuses); config
`configs/printers/ender3-eddy-hwtest.kdl` (no PLACEHOLDER since 2026-12-02: Z
`invert-direction #false` measured, probe `offset x=-40 y=-10` user-stated). Where a test below names EXP1.4/
EXP1.5 or 400 kHz, the user's printer uses this instead.

**Z session rule (every test that energises Z on the Ender 3).** Z is
belted through a geared motor and **drops** when the drivers release:
at the end of every `kiseki-cli machine` run (also the interactive one),
on `disable`, `shutdown` and M84, 5 s after the host program dies, at
reset and power-up, and on a device-side `Shutdown`-severity fault (host
loss and the firmware self-checks of `docs/protocol.md`, heater or not)
(`faulted-release-timeout` is "off" in the first-run config: a faulted
machine holds Z until the user acts). **End of input also releases, with
no confirmation**: Ctrl-D, an ended pipe, a closed terminal and a dropped
SSH session all end the session (the CLI prints the warning if it can),
and Z falls. Run the session on the machine itself or inside
`tmux`/`screen`; never pipe commands into it. So: run every
Z step of a test in **one interactive session** (`kiseki-cli --config
configs/printers/ender3-eddy-hwtest.kdl machine`, one command per line; it
warns before anything that releases and asks for `quit` twice).
**Start:** carriage supported (resting on the bed or a block), bed
clear; lift the carriage by hand to **20 mm above the bed measured with
a ruler (never above 22 mm)** and hold it, `enable`. (The first-run
`max-descent` 25 = 22 + 3: the budget covers that lift and no more; it
is a last guard against a runaway sequence, not a stop at the bed. Every
test below that lowers Z blind starts from that measured lift.) **End:** Z
lowered to a few mm or a block under the carriage, hand under it,
`quit`, `quit`. Do not press Ctrl-C with the carriage over the bed (it
releases 5 s later).

**Order for the first run on the Ender 3** (added 2026-12-01, ksk-qp36,
fix round): **195** (I2C waveform with the internal pull-ups, drivers
off: FIRST, before the chip-ID test), 90, 91 (chip and bus, drivers
off), 191, 192 (Z axis facts, with `configs/printers/ender3-hwtest.kdl`; then
the Z direction is filled since 2026-12-02), 190 (first light with the eddy config, drivers
off), 93, 94, 193 (getting to the bed), 95, 96 (calibration), 194
(approach bounds), 98, 97, 99, 100, 101, 102, 103, 104. 92 is the
400 kHz / external pull-up version of 195 (other boards); 105 is not
this printer. Tests 190-195 are at the end of this section. **Needs the
user at the printer:** 191 to 194 and 94 to 104 (Z moves or the coil is
handled); 195, 90, 91, 93 and 190 need the wiring done but no motion
(the analyser for 195).

## 90. Probe image, chip detect and ids (SKR Mini E3 V3.0)

**Image:** the config's image, `cargo build-fw configs/printers/ender3-eddy-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** the STM32 LDC1612 driver's init (`fw/kiseki-fw-stm32/src/probe.rs`, ksk-g84e).
- **Do:** after 195. The user's wiring (section header): EXP1.8 (PA9,
  SCL), EXP1.6 (PA10, SDA), 5 V from EXP1 pin 1 (the coil board
  regulates), GND; build the image in the section header; check the
  defmt log lines `ldc1612 bus I2C1 (SCL PA9, SDA PA10)` and
  `ldc1612 bus: SCL 0x9 SDA 0xa at 100 kHz, internal pull-ups true`; `kiseki-cli --config
  configs/printers/ender3-eddy-hwtest.kdl machine "eddy-probe"` (drivers off: the
  command does not enable). (Other boards: EXP1.4/EXP1.5, 3.3 V from SPI1
  pin 7 unless the coil board has a regulator.)
- **Expected:** reply `Ok` with ids 0x5449 / 0x3055 and the log line
  `ldc1612: at 0x2a`; address 0x2B (ADDR low) gives `NoChip`; with
  the coil board unpowered `NoChip` or `Bus` within a few ms, USB and the
  status LED unaffected.
- **Also (merged former 90):** note whether the coil board has a CLKIN
  oscillator (the config's `reference-clock` is required; VERIFY its
  `hz=`); with SDA or the coil board unplugged configuration fails
  `NoChip`, Z homing refuses with that message, X/Y still work.

## 91. I2C bus on header pins and a build/config mismatch

- [ ] **Closes:** the `scl=`/`sda=` form (`EddyProbeBus::Pins`), once the
  firmware drives a bus there.
- **Do:** the user's wiring (EXP1.8/EXP1.6), `i2c-bus "probe"
  scl="main:EXP1.8" sda="main:EXP1.6" { speed-khz 100; internal-pull-ups
  #true }` and `eddy-probe "eddy" bus="probe"` (ksk-i5di), `machine "eddy-probe"`.
- **Image:** `cargo build-fw configs/printers/ender3-eddy-hwtest.kdl --device main`
  (the config's bus, clock and pull-ups).
- **Expected:** chip ids read. A device-side `Bus` refusal ("built for another
  I2C bus than the config's") is now reachable only with an image built for
  OTHER options than the config, and the build-hash check refuses such an image
  first, at bring-up, with the `runs firmware that was not built for this config`
  text (the host never gets to configure the probe). So the `Bus` path
  (defence in depth, `docs/eddy-probe.md`) is exercised by running the config
  with `--allow-firmware-mismatch` against the other image: build once without
  the probe options (`cargo build-fw btt-skr-mini-e3-v3.0 --board`, bus
  PB6/PB7), run `kiseki-cli --config ... --allow-firmware-mismatch machine
  "eddy-probe"`: a WARNING line with both hashes, then configuration is refused
  `Bus` with the host message naming the eddy-probe option, and the device log
  names the pins it was built for (PB6/PB7); Z homing refuses with that message.
  Without the flag the same image ends at bring-up with the build-hash refusal.
- **Also (bus clock and pull-ups):** OBSOLETE since ksk-i5di: the clock and
  pull-ups are no longer in the image, so there is no mismatch to refuse;
  test 246 covers switching them at run time instead.

## 92. I2C waveform on the analyser

(Boards with external pull-ups at 400 kHz. The user's Ender 3 runs 195
instead.)

- [ ] **Closes:** 400 kHz timing and the pull-ups (`fw/README.md` wiring).
- **Do:** logic analyser (and a scope for edges) on SCL/SDA during
  configuration and sampling.
- **Expected:** SCL 400 kHz or a little below; rise time (30 to 70 %) at
  most 300 ns (fast mode); if slower, add 2.2 kOhm pull-ups to 3.3 V
  (VERIFY which pull-ups the SKR's PB8/PB9 and the coil board have);
  register reads as START, 0x54, reg, Sr, 0x55, 2 bytes, STOP; no early
  STOP; reset write 0x1C 0x80 0x00 after the two id reads.

## 93. Sample rate and jitter

- [ ] **Closes:** the poll loop (1 ms) and the sample ticks.
- **Do:** stream with decimate 1 for 10 s at 250 samples/s (RCOUNT 2999,
  12 MHz) with the machine idle, then while USB is busy (status polls,
  a moving axis).
- **Expected:** 250 ± 1 samples/s, none dropped (batch bound 15 ms = 266/s), no error readings;
  intervals between sample ticks 4.0 ms ± 1 ms (poll quantisation; ± 2 ms
  at 100 kHz), never above 6 ms (8 ms at 100 kHz); STATUS polls 1 ms
  apart on the analyser (2 ms at 100 kHz with a 10 µs bit, each poll with
  data about 1.4 ms long; with the slow-rise SCL period measured in 195,
  about 16 µs, a poll is about 2.4 ms and the poll rule spaces STATUS
  reads by the poll plus 0.5 ms, about 2.9 ms, ksk-yr89; sample intervals
  then up to about 8 ms). Without the analyser: `machine "eddy-probe"` prints
  the device's poll timing (`kiseki/eddy-probe/stats`): longest interval
  between polls at most max(2 ms, poll + 0.5 ms) + 0.5 ms task latency.

## 94. Raw frequency sanity vs distance; chip error flags

- [ ] **Closes:** register defaults (dividers, IDRIVE, deglitch).
- **Do:** with X/Y homed and the coil over the bed, read the probe at the
  top of Z and at a few hand-jogged heights down to paper contact.
- **Expected:** no flag other than AHE (FAR) far from the bed, none at
  all at 0 to 5 mm (UR/OR/WD/AE in DATA, ALE/ZC in STATUS); frequency rises
  monotonically towards the bed, a spread of at least 0.3 % over 0 to
  5 mm; f_IN below f_REF / 4 (otherwise raise `fin-divider`). Amplitude
  errors: adjust `drive-current` (IDRIVE) or the coil height.
- **Also (chip error flags, fix round):** log the raw readings (`machine
  "eddy-probe"` prints FAR counts) from the top of Z down to the bed at the
  configured `drive-current`. Expected: STATUS ERR_AHE (FAR) only far
  from the bed (above the calibrated range) and none at 0 to 5 mm; no
  ERR_ALE, UR, OR, WD, ZC anywhere; DATA bit 28 (ERR_AE) never set
  (ERROR_CONFIG 0xE0FC routes no amplitude flag into DATA); the AHE flag
  appears per conversion (cleared by the STATUS read). If AHE persists
  inside 0 to 5 mm, lower `drive-current`.

## 95. Guarded zjog on the real machine
- [ ] **Closes:** the manual jog bounds (`zjog`, fix round budget; 5 mm
  per jog since 2026-12-01).
- **Do:** **a copy of the first-run config with `calibrate { max-descent
  8 }`** (the budget is exercised with this small value so the nozzle is
  never commanded blind below a safe height; never exhaust the first-run
  25 on the real bed). One session (Z session rule, but the carriage
  lifted to **15 mm above the bed, measured with a ruler**). The lowest
  height this test commands is 15 + 1 - 8 = **8 mm above the bed**; check
  the ruler before the first downward jog. `home x y; eddy-probe-calibrate
  start`, then:
  1. `zjog 1` (must go up: 16 mm);
  2. `zjog -5.5` (refused: over 5 mm per jog);
  3. `zjog -5` (moves exactly 5: 11 mm), `zjog -2.5` (8.5 mm; down 7.5
     of 8);
  4. `zjog -1` (refused: 8.5 > the budget of 8, nothing moves), `zjog
     -0.5` (accepted: 8 mm above the bed, down 8 of 8), `zjog -0.1`
     (refused);
  5. `eddy-probe-calibrate abort`, `eddy-probe-calibrate start`, `zjog -0.1`
     (refused: the budget survives the abort);
  6. `zjog 5` three times (13, 18, 23 mm: up 16 = 2 x 8, net up 8), then
     `zjog 0.5` (refused: net up and total up bounds);
  7. `eddy-probe-calibrate reset-jog` (prints the warning; the nozzle is 23 mm
     up and visibly clear), `eddy-probe-calibrate abort`, `zjog -0.1`
     (refused: no session).
- **Expected:** each refusal says why and moves nothing; every accepted
  step moves Z by exactly the asked amount (feeler / ruler); the nozzle
  is never below 8 mm above the bed.
- **Also (top of the axis):** with Z homed before `start`, an up jog past
  the axis top is refused. With Z unhomed the top is unknown: starting
  near the top (say 240 of 250 mm) the net-up allowance (8 mm here, 25
  in the first-run config) can reach it and the carriage stalls against
  the top (not the bed); do this part from mid-travel only and check the
  refusal at the net-up bound.

## 96. Calibration run

- [ ] **Closes:** the calibration procedure and fit (`eddy-probe-calibrate`).
- **Do:** one session (Z session rule: carriage lifted to 20 mm, ruler,
  first-run `max-descent` 25): home X Y, `eddy-probe-calibrate
  start`, `zjog 1` (must go up), bring the nozzle to the paper with
  guarded jogs of your choosing (`zjog -5` while far, then smaller),
  `eddy-probe-calibrate accept`. End with the carriage supported.
- **Expected:** fit RMS <= 0.05 mm (eddy-ng typically reports a few µm),
  monotonic, the generated `<printer>.eddy-probe.kdl` written next to the
  config; a reading after moving to Z 2 agrees with 2.0 within ±0.025 mm.
- **Also (backlash, fix round):** watch the sweep: one move up to 5.5 mm,
  then 0.1 mm steps **down** to the paper height, never below it. Then
  home Z and read the probe at Z 0.5, approached once from above and once
  from below: the difference is the screw's lash as the probe sees it
  (the calibration and homing both approach downward, so it should not
  enter the homed Z); report it.

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** `eddy accept` through the daemon: 51 points 0.000..5.000 mm, 3141486..3165233 Hz, fit RMS 0.0025 mm (largest 0.0060 mm). Free air 3135.0 kHz is 6.5 kHz below `f_lo`, inside one span (23.7 kHz).

## 97. Repeatability of Z homing

- [ ] **Closes:** probe Z homing accuracy.
- **Do:** one session (Z session rule). Unhomed starts must be below
  the config's `home-max-approach` (10 mm, a first-run setting): home Z 5 times from unhomed starts of 3,
  5 and 8 mm (raise with `eddy-probe-calibrate start; zjog <mm>;
  eddy-probe-calibrate abort`, which leaves Z unhomed), then 5 times with Z
  homed from 5, 10, 20 and 28 mm (`move Z..`; `position-max` is 30; the
  homed path is bounded by the known-Z floor, not by 10 mm). After each,
  record Z and a dial indicator / feeler reading at the same XY. End
  with the carriage supported.
- **Expected:** spread of the homed Z (or of the indicator) within about
  ±0.01 mm across both kinds of start; report the numbers.

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** by the probe's own reading only (no gauge): after each homing, at Z 4.000, the probe read 3.9440..3.9484 mm over 6 runs, then drifted over 40 runs from 3.937 to about 3.920 mm (scatter about +-3 um run to run; drift not explained) and stayed 3.917..3.924 mm over 20 runs at 5 mm/s. The reading is about 0.06 to 0.08 mm below the commanded 4 mm (not explained).

## 98. Probe homing from near the bed

- [ ] **Closes:** the lift-first path of probe Z homing (ksk-g84e, host round).
- **Do:** only after 191 (direction verified: the lift below is blind).
  One session (Z session rule). After a calibration, move Z (homed) to
  about 1 mm above the bed and `home z`; then repeat from 2.5 mm (below
  trigger 2 + safe start 1). If the lift goes down, `invert-direction`
  is wrong: hand under the carriage, stop.
- **Expected:** homing first lifts 4 mm (`max(2 x retract, 2 + 1 + 1)`),
  then approaches and homes normally; the nozzle never moves down before
  the lift.
- **Also (re-arm lift, fix round):** if a homing ever reports the probe
  already past the trigger at arm, it lifts once (`2 x retract` clamped to
  the axis top when Z was homed, else 3 mm = trigger 2 + 1), reads again
  and either retries once or refuses; it never lifts a second time.

## 99. Trigger overshoot at speed

- [ ] **Closes:** the latency budget (about 8 ms from crossing to stop at
  250 samples/s on a 400 kHz bus, about 10.1 ms at 100 kHz with a 10 µs
  bit, about 11.5 to 12 ms at the slow-rise SCL period (195),
  `docs/eddy-probe.md`).
- **Do:** one session (Z session rule), Z homed, start at 8 mm. Home Z
  at 2, 3, 4 and 5 mm/s (`homing { speed }`; Z `max-velocity` is 5 in
  the first-run config); record the reported overshoot and stop latency.
  The approach runs 1 mm steps (2/3 mm near the trigger) at `max-accel
  100`: a step reaches its cruise speed after v^2/(2a) (0.125 mm at
  5 mm/s), so the trigger normally fires at the commanded speed; if it
  fires in a step's last 0.125 mm the speed is lower: report the speed
  at the trigger instant (from the step's position at the stop, or the
  analyser on STEP) and compare with that.
- **Expected:** overshoot at most about speed-at-trigger x the latency
  for the SCL period measured in 195: 10.1 ms at a 10 µs bit (30 µm at 3
  mm/s, 51 µm at 5 mm/s), up to about 12 ms at the slow end (36 µm at 3
  mm/s, 60 µm at 5 mm/s); the nozzle never touches
  the bed during the approach.

## 100. Latency from conversion end to the stop

- [ ] **Closes:** the firmware share of the latency budget (about 1.95 ms,
  `docs/eddy-probe.md`), the 0.5 ms task-latency estimate.
- **Do:** spare pin toggled in a debug build when `eddy_probe_sample` pushes, and
  analyser on SDA (end of the LSB byte) and on the Z STEP pin during an
  armed approach.
- **Expected:** last STEP pulse at most 2 ms after the LSB read of the
  first sample past the threshold, and that read at most 1.5 ms after
  UNREADCONV was set (STATUS poll times).

## 101. Coil unplugged mid-approach

- [ ] **Closes:** the armed-probe error path (`EddyProbeError` / `EddyProbeStale`).
- **Do:** one session (Z session rule). Start a Z homing from 8 mm with
  Z unhomed (or from up to 28 mm with Z homed: the known-Z floor
  bounds it) and pull the coil board's I2C cable (or its power) during
  the approach. Hand on the power switch and under the carriage: the
  fault keeps Z energised (`faulted-release-timeout "off"`) until
  `recover` or the end of the session.
- **Expected:** Z stops within milliseconds (bus error or stale), the
  device latches a `EddyProbeError`/`EddyProbeStale` `StopMotion` fault, homing
  fails, the machine faults; nothing continues towards the bed.
- **Also (broken coil, delta review):** the coil itself open (cut or
  lifted trace, or a jumper removed in series with it) and then shorted
  (a jumper across it), the I2C bus intact. First stationary: `machine
  "eddy-probe"` shows errors (WD, ZC, UR or ALE), **never AHE / FAR alone**;
  then an armed approach from 8 mm unhomed (hand on the power switch): refused
  at arm or stopped at once with a fatal flag. This settles the VERIFY in
  `docs/eddy-probe.md` ("open or shorted coil"); if an open coil reads
  AHE only, it would pass as "far": record it and open a bean.
- **Also (homed approach floor, delta review):** Z homed, then raise
  `drive-current` until `eddy-probe` reads FAR at 2 mm above the bed (or lift
  the coil on its mount), hand on the power switch, `home z`: the nozzle
  stops about 0.5 mm above the bed (trigger 2 - 1.5 mm) without touching
  it, the machine faults with the "approach floor" message. Restore
  `drive-current`.

## 102. Bus faults mid-approach

- [ ] **Closes:** timeouts, bus recovery and the stop on faults.
- **Do:** one session (Z session rule). During a Z approach at 5 mm/s
  (the Z `max-velocity`) from 8 mm unhomed or from up to 28 mm with Z
  homed (hand on the power switch and under the carriage), pull in turn
  SDA, SCL, the coil board's power, and short SDA to GND; then restore
  it. The approach moves in 1 mm steps with a 20 ms pause: pull during
  a step (watch it move).
- **Expected:** each time Z stops within 15 ms (`EddyProbeError` on `Bus`,
  or `EddyProbeStale` within `stale_ticks`; at 100 kHz a transfer times out
  after 4 ms); USB stays up, the IWDG does not
  reset, the log shows `SdaStuck`/`SclStuck` at most every 100 failures;
  after restoring the line the next `kiseki/eddy-probe/cfg` (or the
  automatic restore) works without a reboot.
- **Also (fix round):** every bus await is under `with_timeout(1 ms)` (4 ms at 100 kHz):
  with SDA shorted to GND the task must not hang (the log keeps showing
  failures every 10 ms), and an armed approach stops on `Bus` or stale.
- **Also (ksk-yr89, bus clear on slow pull-ups):** on the 100 kHz
  internal-pull-up image, after restoring the line the first recovery
  must report the bus free (no `SclStuck`/`SdaStuck` line once the line
  is back): the clear now waits up to 50 µs for each SCL rise before
  counting its high half (`i2c::RISE_WAIT_US`). A `SclStuck` with every
  line connected means the rise is slower than 50 µs: report it.
- **Also (ldc fix round, lines held through the pause):** after a
  failure the task drops the driver and holds SCL/SDA as released GPIOs
  with the internal pull-ups for the whole 10 ms pause (before, the
  STM32 pins went to analog mode and floated on this wiring). With the
  analyser (optional) on the first-run image: during the pauses between
  failures both lines sit high, no stray edges.

## 103. CPU cost at the step-rate limit

- [ ] **Closes:** the sampling task's cost.
- **Do:** run a Z move near the step-rate limit with the probe sampling
  at 250 samples/s and streaming; read the longest motion tick (logged
  every 10 s) and compare with the same move with the probe off
  (no `eddy-probe` `--config-node`).
- **Expected:** no `Late` or tick-overrun fault; longest tick grows by at
  most a few µs (I2C and DMA interrupts only).
- **Also:** the probe task shares the executor with the supervisor;
  blocking parts (embassy BUSY waits up to the transfer timeout, 1 ms or
  4 ms at 100 kHz; bus recovery about 0.15-0.2 ms, at most about 0.7 ms)
  delay it: with SDA shorted, check no supervisor deadline or host-loss
  timer misfires.
- **Also (ldc review note 9):** on the STM32 every good transfer
  busy-waits in thread mode after its DMA (`wait_tc`, BUSY): computed
  about 0.2 ms per register read at 100 kHz (0.3 ms with slow edges),
  0.55 to 0.9 ms per poll with data. Measure it (a GPIO toggled around
  the task's poll, or the executor's idle time) and record it.

## 104. Thermal drift observation (information only)

- [ ] **Closes:** nothing: information only (temperature compensation is
  not wanted, user decision 2026-12-01; bean ksk-azb8 scrapped).
- **Do:** after calibrating cold, park the nozzle at Z 2 and log the probe
  height while the bed heats to 60 °C and stays there 20 min (hotend cold,
  then hot).
- **Expected:** a record of the apparent height drift against bed and
  hotend temperature; no pass/fail.
- **Also:** home Z cold and hot (bed 60 °C) and compare with a feeler at
  Z 0.2: the error the probe homing makes hot (expected up to about 1 mm,
  undetected and not compensated; docs/eddy-probe.md, "Temperature
  drift"). Optional; no heater is in the first-run config.

## 105. Probe on the toolhead, Z on the mainboard (relay)
- [ ] **Closes:** probe homing with the probe on another device than
  the Z motors (host relay path; simulated in
  `eddy_probe_on_another_device_than_the_z_motors`).
- **Do:** only once an EBB36 image with a probe bus exists
  (`--config-node 'eddy-probe "p" scl="main:I2C.3" sda="main:I2C.4" {}'`, bean ksk-b255): home Z at 2 and 5 mm/s
  with the coil on the EBB36 and Z on the mainboard; record stop latency
  and overshoot.
- **Expected:** stop latency below the 8 ms budget plus one link round
  trip; overshoot at most speed x that; homed Z as repeatable as in 97.

## 190. First light: the eddy config on the real device, drivers off (needs the user)

**Image:** the config's image, `cargo build-fw configs/printers/ender3-eddy-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** the host's probe bring-up against a real device
  (`EddyProbeRt::connect` has only run on the simulator) and the `eddy-probe`
  readout with nothing moving (ksk-qp36 prerequisites).
- **Equipment:** the Ender 3, SKR with the image from the section header
  (`cargo build-fw configs/printers/ender3-eddy-hwtest.kdl --device main`; the 100 kHz and internal pull-ups come from its `i2c-bus` at run time since ksk-i5di), coil board wired (195, 90), the
  carriage resting on the bed or a block (motors never enabled); a
  ruler or feeler stack; a steel sheet.
- **Do:** `configs/printers/ender3-eddy-hwtest.kdl` (no placeholder left; the
  offset is user-stated, check it with a ruler); `kiseki-cli --config
  configs/printers/ender3-eddy-hwtest.kdl machine "eddy-probe"` (does not enable)
  with the coil in free air (lifted well away from any metal), then held
  by hand about 10, 5, 3, 2 and 1 mm above the sheet, `eddy-probe` at each.
- **Expected:** bring-up prints no probe warning and `eddy-probe` shows ids
  0x5449 0x3055, "not calibrated", and a reading: in free air FAR
  (amplitude-high) or a steady frequency; near the sheet a frequency that
  rises as the coil gets closer, no error flags at 1 to 5 mm. Record the
  free-air frequency (or FAR) and the frequency at each height: they are
  the input for the plausibility span check in 194. No motor energised
  at any time.

## 191. Z direction and rotation distance (needs the user)

**Image:** the image of the config each step runs: `cargo build-fw configs/printers/ender3-eddy-hwtest.kdl --device main` for `ender3-eddy-hwtest.kdl`, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` for `ender3-hwtest.kdl`; they derive different options, so reflash when you switch (Common setup).

- [ ] **Closes:** the PLACEHOLDER `invert-direction` of stepper "stepper-z" (named "z" before ksk-xnrj) in
  `configs/printers/ender3-eddy-hwtest.kdl` and a check of the user-stated
  `rotation-distance 8` (Z is belted through a reduction gear; the
  2026-11-30 session never moved Z). **Precondition of every test that
  lifts Z blind** (95, 96, 98, 194) and of every probe millimetre bound
  (a rotation distance 4x off makes the 10 mm approach bound 40 mm).
- **Equipment:** the Ender 3, VM on, `configs/printers/ender3-hwtest.kdl`
  (loads as committed), a ruler, dial indicator or calipers on the
  carriage; the bed clear; a block that holds the carriage about 30 mm
  up.
- **Do:** one `kiseki-cli` invocation per move releases Z at its end,
  so: carriage on the block (Start), `enable`, then the low-level
  per-motor move used on 2026-11-30 (`kiseki-cli move`, as in tests 31
  and 187) on the Z motor: +1600 microsteps (one revolution at 16
  microsteps) and back, slowly (at most 2 mm/s), the hand under the
  carriage at every end of an invocation; measure the carriage travel.
  Repeat three times, then once with 5 revolutions. If the low-level
  tool cannot hold Z between invocations, do the direction part only
  (a short + move, watch which way), **fill `invert-direction` into
  `configs/printers/ender3-eddy-hwtest.kdl` from it first** (the file does not
  load until both PLACEHOLDERs are filled: put a provisional value in
  `offset x= y=` too, e.g. 0 0, nothing in this test uses it), and then
  do the distance part in the interactive session with that config
  (carriage resting on the 30 mm block, `enable`, `home x y`,
  `eddy-probe-calibrate start`, `zjog 1` first: it must go **up**; then
  `zjog 5` four times = 20 mm believed, measure). A wrong guess for
  `invert-direction` moves that first 1 mm jog down, harmless with the
  carriage 30 mm above the bed (the block is under it, not the bed).
  Replace the provisional `offset` with the measured one afterwards.
- **Expected:** 8 mm of carriage travel per revolution (user-stated;
  record the measured value, and if it differs, correct the config
  before anything else). The sign that lifts the nozzle away from the
  bed is "+": if +microsteps lowered it, `invert-direction` is the
  opposite of what the move used. Record it, fill it in, and note the
  motor sound and whether 0.58 A lifts the carriage without lost steps
  (raise `run-current` within `max-current` if not). End: carriage on the
  block.

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** with `invert-direction #true` the calibration session's `eddy jog 1` moved the nozzle DOWN: the Z stepper is `invert-direction #false` (all Ender 3 configs corrected). Rotation distance: belt 40 through an 80:16 gear = 8 mm per motor revolution, user-stated; not measured with a ruler (user: the scale is fine). 0.58 A lifted and held the carriage.

## 192. Z with the motor disabled and at reset (needs the user)

- [ ] **Closes:** what the belted, geared Z does when not energised (the
  user states it drops), and how far `enable` holds a hand-lifted
  carriage (the start of every session, Z session rule).
- **Equipment:** as 191; a block or a hand under the carriage; the bed
  clear under the nozzle.
- **Do:** carriage lifted by hand to 20 mm (ruler), `enable` in the
  interactive session: does Z hold? Then, hand under the carriage,
  `disable` (warned); then (re-enabled and raised again) reset the board
  (`reboot` or the reset button) and power-cycle it; finally `quit`,
  `quit` with the hand under it.
- **Expected:** `enable` holds the carriage where the hand left it.
  Record for each release: does the carriage drop, how far, how fast,
  does it stop on its own (gear friction) or on the bed. Every release
  in the list of the Z session rule is expected to drop it.

## 193. Getting an unhomed Z to the bed (needs the user)

- [ ] **Closes:** the user's method (decision 2026-12-01): repeated
  guarded jogs of a typed distance inside a calibration session until
  the nozzle touches the bed (`docs/eddy-probe.md`, "User procedure").
- **Do:** one session (Z session rule): Start, carriage lifted by hand
  to 20 mm (ruler; never above 22), `enable`, `home x y`, `eddy-probe-calibrate start`,
  `zjog 1` (must go up), then `zjog -5` while the gap is clearly larger
  than 5 mm, smaller jogs below, `zjog -0.1` and `-0.02` with paper;
  `eddy-probe` at about 5 mm on the way. Then `eddy-probe-calibrate abort`, `zjog`
  is refused outside the session; End.
- **Expected:** the nozzle ends where intended without touching the bed
  harder than the paper; each jog moves exactly its distance; `eddy-probe`
  shows a frequency clearly above the free-air one (190) and no flag;
  the budget (`max-descent` 25) is never reached by a normal approach
  (20 mm lift); do not try to reach it here (test 95 exercises it with
  a small budget). Record how many jogs
  and how long it took.

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** done by the user with `eddy jog` through the daemon: about 74 mm of descent (the carriage started much higher than 20 mm), three `reset-jog` budget resets, then paper. The 5 mm jog limit and the budget made this slow: ksk-nbu7 (user: rework).

## 194. Approach bounds on hardware: a probe that does not see the bed (needs the user)

- [ ] **Closes:** the ksk-qp36 checks (`docs/eddy-probe.md`, "Approach
  bounds"): implausible start refused, the optional unhomed bound
  `home-max-approach` (10 mm, written in `ender3-eddy-hwtest.kdl` for the
  first runs; since ksk-k3gr the default is the Z travel), the range
  entry stop of the continuous far move, the in-range progress check. Before the
  first real Z homing (98). After 191 (direction and rotation distance
  are preconditions).
- **Equipment:** calibrated probe (96), a feeler gauge, a ruler, hand on
  the power switch for every approach.
- **Do:** one session (Z session rule), X/Y homed:
  (a) Plausibility: compare the free-air frequency from 190 with the
  calibration's `f_lo`, `f_hi` (the calibration file): it must lie within
  one span below `f_lo`. Then, on a **copy** of the calibration file
  (`calibration` pointing at it), multiply every frequency (`f_lo`,
  `f_hi`, the points) by 1.33 and keep its `settings` line unchanged
  (changing `reference-clock` in the config would only trip the
  settings check, "made with other chip settings", not the plausibility
  check), restart the session and `home z`: refused before any motion
  with "plausible" in the message; restore the calibration.
  (b) No metal / coil lifted: the nozzle about 12 mm above the bed (193's
  jogs, then `eddy-probe-calibrate abort`; above the config's explicit
  10 mm bound on purpose, so the bound ends the approach before the bed;
  without that line the approach would run the Z travel, the accepted
  trade-off); lift the coil off its mount and hold it in free air, `home z`.
  (c) Coil lifted mid-approach: `recover`, raise the nozzle to about 8 mm
  (the fault left it about 2 mm up), coil on its mount, `home z`; once
  the continuous move has stopped at about 4 mm and the short steps run,
  pull the coil up away from the bed by hand.
  (d) Normal: `recover`, raise to about 8 mm, coil back, `home z`. End
  with the carriage supported.
- **Expected:** (a) the free-air frequency inside the span (else report
  the numbers: the span rule needs changing); the scaled file refused
  with nothing moved. (b) Z travels exactly 10 mm (measure) and stops
  about 2 mm above the bed; the machine faults with "did not see the bed within the unhomed approach
  bound 10.0 mm (`home-max-approach`)", in one continuous move; Z stays
  energised (faulted-release "off"). (c) Z stops within one step of the
  pull, faults with "then far"; nothing reaches the bed. (d) Z homes: one
  smooth move from 8 mm down to about 4 mm (a short stop there), then
  three or four short steps (2/3 mm in the last 4 mm) with a short pause
  between them (audible); record the approach time from 8 mm (about 2.5
  s expected at 3 mm/s; report it). After a fault, `recover` and `home z`
  again works from where Z stopped (no raise needed; ksk-k3gr).

## 195. I2C bus with the internal pull-ups at 100 kHz, drivers off (needs the user)

**Image:** the config's image, `cargo build-fw configs/printers/ender3-eddy-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

> **User decision 2026-12-01: the analyser leads are not moved for this
> test.** The first run judges the bus by its behaviour alone: the boot log
> line, the chip ids read (test 90), the count of `Bus` errors and probe
> faults in the log over 10 minutes of sampling, and the sample rate the
> host sees (test 93: about 250 samples/s; a rate that sags means polls
> are running long). **Pass without an analyser:** ids correct, no `Bus`
> error and no probe fault in 10 minutes, sample rate as in test 93. The
> analyser items below (decoded frames, SCL period, poll cadence) and the
> oscilloscope rise time are optional follow-ups, to be done only if the
> bus shows errors. Not measured in that case: the real SCL period and
> therefore the real stop latency (assume the slow-rise figures, about 12
> ms, until the firmware reports its transfer time, bean ksk-yr89).
> **Since ksk-yr89 the firmware reports it:** `machine "eddy-probe"` prints
> "eddy probe polls with data ...: N, each MIN..MAX us (typical T us),
> longest interval between polls I us". Record all four. A poll with data
> is three 47-bit reads: SCL period about T / 141 (10 µs nominal: about
> 1 410 µs; the slow-rise worst case about 2 400 µs). Expected: T between
> 1 410 and 2 500 µs, I at most max(2 000, MAX + 500) + 500 µs. The
> firmware share of the stop latency is then about I + MAX + 0.6 ms;
> enter it in `docs/eddy-probe.md` "Latency budget and overshoot".
> **Fail: MAX above 3 000 µs** (a bit slower than about 60 kHz
> effective): the task tolerates transfers up to the 4 ms timeout, which
> gives STATUS reads up to about 12.5 ms apart and a stop latency near
> 25 ms (`docs/eddy-probe.md`), so such a bus is reported, not accepted.


- [ ] **Closes:** the user decision of 2026-12-01 (100 kHz on the STM32's
  internal pull-ups, the coil board has none): the bus works at all, at
  what real SCL period, and with how many errors. **The first probe
  hardware test**, before 90 (chip ids).
- **Equipment:** the 24 MHz fx2 logic analyser (digital only: 41.7 ns
  resolution, an input threshold of about 1.4 to 1.6 V, which is not the
  LDC1612's 0.7 x VDD = 2.31 V input level, SNOSCY9A Rev. A p. 7). **The
  analyser leads must move** from the EXP1 PB8/PB9 pins (where the
  step-mirror and fan tests left them) to **PA9 = EXP1 pin 8 (SCL) and
  PA10 = EXP1 pin 6 (SDA)**, plus GND: needs the user at the board. The
  coil board wired as in the section header; motor supply off or the
  motors never enabled; the image from the section header. Optional: an
  oscilloscope for the rise time.
- **Do:** boot; check the log lines `ldc1612 bus I2C1 (SCL PA9, SDA PA10)` and
  `ldc1612 bus: SCL 0x9 SDA 0xa at 100 kHz, internal pull-ups true`; capture and decode I2C during
  `kiseki-cli --config configs/printers/ender3-eddy-hwtest.kdl machine "eddy-probe"`
  (configuration and sampling; does not enable) and then 10 minutes of
  sampling with the probe configured (`defmt` log on RTT or the daemon
  log).
- **Expected (analyser terms; every item is something it can show):**
  - idle: both lines high (the analyser's threshold), no activity before
    the first command;
  - decoded frames: START, 0x54, register, ACK, Sr, 0x55, ACK, 2 data
    bytes, STOP (ids 0x5449 and 0x3055 at registers 0x7E and 0x7F) with
    an **ACK on every address and register byte and no NACK** (the
    deliberate address probe in 91 excepted) and no decoder error, over
    several thousand frames (10 minutes at 250 samples/s is about 300 000
    polls; decode a few seconds, count errors over the whole run in the
    log);
  - **actual SCL period** (rising edge to rising edge at the analyser's
    own threshold, measure a few hundred): nominal 10 µs; slow rise
    stretches it, because the master counts the high time only after it
    sees SCL high. **Expected 10 to about 17 µs** (about 60 kHz at the
    worst-case 55 kOhm / 100 pF pull-up and capacitance: RC 5.5 µs,
    about 6.6 µs to the STM32's input level); the period minus 10 µs
    approximates the master's rise detection delay, a usable proxy for
    the rise time. **Fail: a period above 20 µs** or varying by more than
    a few µs between bytes (report it, do not continue to 90);
  - poll cadence: STATUS polls start 2 ms apart when the period is near
    10 µs; with a stretched period (about 16 µs) a poll (STATUS + DATA,
    about 2.4 ms) is longer than 2 ms and the poll rule starts the next
    one 0.5 ms after it ends (about 2.9 ms apart, ksk-yr89; never back to
    back): record the cadence and the poll length and compare them with
    the device's report (`machine "eddy-probe"`), they feed
    `docs/eddy-probe.md` "Latency budget and overshoot" (about 12 ms stop
    latency at the slow end);
  - no `Bus` failure, no `SdaStuck`/`SclStuck` and no bus-recovery line
    in the defmt log over the 10 minutes.
  - **The rise time itself (30 to 70 %), the 0.7 VDD level and the data
    set-up are NOT judged by the analyser.** They need an oscilloscope:
    optional extra step, SCL and SDA idle-high and during `eddy-probe`:
    expect about 1.7 µs (0.6 to 4.7 µs), above the 1 µs the I2C
    specification allows at 100 kHz (record it); SDA settled before each
    SCL rise; SCL high above 2.31 V. Without a scope the decoded ACKs, the
    SCL period and the error-free run are the evidence.
  If frames fail, NACK or the SCL period is above 20 µs: report it, do not
  continue to 90 (the options then are a shorter cable or another wiring:
  user decision).

## Octopus V1.1 H723 first power-up (106-115)

Firmware: `cargo build-fw btt-octopus-v1.1-h723 --board`
(STM32H723ZE, `thumbv7em-none-eabihf`, USB, Katapult at `0x0802_0000`;
`fw/README.md` "Octopus V1.1 H723"). The image drives all 8 sockets as
motors (STEP on four ports, ksk-kv0j; tests 116-121; keep driver modules
out until 116), no CAN (ksk-no9u), no probe bus
(ksk-19g5); heaters BED/HE0..HE2, fans FAN0..FAN3 and thermistors
TB/T0..T2 are usable, HE3, FAN4 and FAN5 are held off and T3 is sampled
but not reported (ksk-fqp8). Bean ksk-rm47.

The order is a safe first power-up: run the tests in this order and stop
at the first unexpected result. Do test 74 first. Until test 113, no
driver modules in the sockets and no heaters, fans or thermistors
connected (resistors from test 112 on, lamp loads only in 113). The
watchdog is established (110) and the outputs are measured in every
state, the refusal and reset-loop states included (111), before any load
is switched.

## 106. H723: chip, crystal and supply configuration (no Kiseki yet)

- [ ] **Closes:** the board file's UNVERIFIED crystal (12 MHz), the chip
  marking, VDD33USB (`chip/h7.rs` `after_init`), the LDO sanity check.
- **Equipment:** magnifier, multimeter.
- **Do:** read the MCU marking (must say STM32H723ZET6; anything else:
  stop, wrong variant file) and the marking on Y1 (12.000 MHz expected).
  With the board running its shipped firmware (or Katapult), measure
  against GND: the VCAP pins, and the MCU's VDD33USB pin (LQFP144; find it
  from the datasheet pinout, or on the decoupling capacitor next to it).
  Read the option bytes (STM32CubeProgrammer or `probe-rs` over SWD,
  FLASH_OPTSR_CUR): IWDG1_SW must be 1 (software watchdog: the IWDG is
  off after reset until the image starts it; tests 110 and 111 depend on
  it). The LDO choice itself is settled by the part (ST's CMSIS header has no
  SMPS bits for the H723, `docs/decisions.md`); VCAP only confirms the
  core supply regulates.
- **Expected:** STM32H723ZET6, a 12 MHz crystal, VCAP about 1.0 to 1.4 V,
  VDD33USB 3.0 to 3.6 V, IWDG1_SW = 1 (0 = hardware watchdog, always
  on: record it, the Katapult wait would be reset too). If VDD33USB is absent: the image runs
  locked out without a link (`boot check failed: USB: VDD33USB not
  present`, `BootCheck`, LED five flashes, never enumerates): record it,
  bean (the internal USB regulator from VDD50USB, PWR_CR3.USBREGEN, would
  be the change). A crystal other than 12 MHz: change `hse-hz` first (the
  image would run locked out from the HSI, test 108).

## 107. H723: Katapult and first flash

- [ ] **Closes:** the H7 Katapult facts (`docs/katapult-interface.md`:
  application at `0x0802_0000`, request slot `0x2401_FFF8` in the AXI
  SRAM) and the flashing steps in `fw/README.md`.
- **Do:** install Katapult for the H723 with the 128 KiB application
  offset and USB on PA11/PA12 (first time: ROM DFU, `fw/README.md`).
  Leave Katapult's "GPIO pins to set at startup" option **empty**:
  anything there is driven by Katapult itself during its wait, before
  Kiseki's safe levels (a heater pin there would be switched on). Flash
  the image with `flashtool.py`. Then `kiseki-cli bootloader` and check
  Katapult enumerates again (its own USB ids); flash again.
- **Expected:** Kiseki enumerates after the flash (test 109); the
  bootloader request lands in Katapult every time (10 of 10). A miss
  means the request word did not survive the system reset (AXI SRAM ECC
  write buffering: the slot is written as two 32-bit stores into one
  aligned 64-bit word; record it, bean ksk-rm47).

## 108. H723: boot log, crystal check, clocks

- [ ] **Closes:** the 400 MHz clock tree, both crystal checks (before the
  PLL and after init), I-cache on, the clock reset from Katapult's tree
  (`kiseki_fw_support::rcc_reset`).
- **Do:** with a debug probe (SWD on the J72 header; the status LED is on
  SWDIO, so build with `--config-node 'firmware { status-pin "<free pin>" }'` for this test),
  `cd fw && KISEKI_BOARD=btt-octopus-v1.1-h723 cargo run-h7`; read the defmt log (running under the probe has no tool equivalent).
  Boot it once from Katapult too (flash, then reset) and read the log.
  Then build twice with a deliberately wrong crystal (copies of the board
  file with `hse-hz 8_000_000` and with `hse-hz 16_000_000`) and flash
  each.
- **Expected:** `crystal check before the PLL: ~64000 HSI cycles per
  12000 HSE cycles` (57600..70400) and `crystal check: ~4000 device
  ticks per 32000 HSI cycles` (3600..4400), clock `400 MHz (PLL1, VOS1,
  LDO ...)`, timer clock 200000000 Hz, no panic. Booted from Katapult:
  the same two lines (the clock reset runs first; a `boot check failed:
  clock reset: ...` line instead names the step that did not complete:
  record it, bean ksk-rm47). Both wrong-crystal images booted from
  Katapult too: the same lock-out. Both wrong-crystal images (declared 8 MHz: measured
  ~42700; declared 16 MHz: ~85300; 64000 expected) log `boot check failed:
  crystal check failed` before the PLL is set up, then run the 400 MHz
  tree from the HSI locked out (`BootCheck`, detail `0x04` in the top
  byte and the measured count below; LED five flashes then off), enumerate
  on USB, `$CLI --serial $DEV identify` prints `fault reported: ...
  BootCheck ...` and the cause, and `$CLI --serial $DEV bootloader`
  reaches Katapult; nothing is driven (test 111 measures it). Test 156
  covers the same states with a faked failure on the real crystal.

## 109. H723: USB enumerate and identify

- [ ] **Closes:** OTG_HS with the internal FS PHY on PA11/PA12, HSI48 +
  CRS for 48 MHz, CDC-ACM link, the reset cause on the H7.
- **Do:** plug USB-C; `lsusb`, `ls /dev/serial/by-id/`,
  `kiseki-cli --serial <dev> identify`, then `kiseki-cli --serial <dev>
  call kiseki/system/info`. Unplug and replug 5 times. If it never
  enumerates and the log stops after the `app at ...` line with no
  `refusing to run`, the USB supply wait is the suspect (test 106).
- **Expected:** a full-speed device `1209:0001` "Kiseki device" with the
  UID-derived serial; identify shows board `btt-octopus-v1.1-h723`, 0
  motors, 4 heaters, 4 fans, 4 ADC channels, max_message 512; system/info
  shows the reset cause: `software` after Katapult (`pin` alone only for
  the reset button: the image reports `pin` only when no other flag is
  set, because the H7 drives NRST on every internal reset, unverified;
  after pressing reset, `pin` must appear); every replug re-enumerates.

## 110. H723: IWDG with Katapult (before any load)

- [ ] **Closes:** test 45's question on the H7 (does the reset into
  Katapult stop a running IWDG1?), the IWDG1 start/feed, the DBGMCU
  freeze while halted.
- **Do:** build with `--config-node 'firmware { watchdog #true }'`; (a) with `--features
  watchdog-test` (`cargo build-fw btt-octopus-v1.1-h723 --board --config-node
  'firmware { watchdog #true }' --features watchdog-test`): the
  executor hangs 10 s after boot; (b) the normal image under the debug
  probe (`--config-node 'firmware { status-pin "<free pin>" }'`): halt the core in probe-rs for
  2 s, resume; (c) the normal image: `kiseki-cli bootloader`, then wait
  5 s in Katapult and flash.
- **Expected:** (a) reset about 0.5 s after the hang, `system/info`
  shows `independent_watchdog`; (b) no reset after the resume (the IWDG
  is frozen while halted), the link carries on; (c) Katapult stays and
  flashes (if it resets after 0.5 s: the IWDG survives the system reset
  on the H7 too, keep `--config-node 'firmware { watchdog #false }'` the default; recovery as in
  docs/katapult-interface.md: power cycle and enter Katapult before
  Kiseki starts).

## 111. H723: safe pin levels in every state, before connecting anything

- [ ] **Closes:** safe-pins-first on the H7 (every heater, fan, driver
  ENABLE and STEP driven inactive before clock init), the 8 motors' pins,
  the outputs while the image refuses to run or resets in a loop.
- **Equipment:** multimeter, 24 V on the main and bed inputs, NO heaters,
  fans or driver modules connected.
- **Do:** measure each heater output (BED-OUT, HE0..HE3) and fan output
  (FAN0..FAN5) against its supply, and every socket's EN (3.3 V =
  disabled) and STEP (0 V) pin: at power-on, during Katapult's wait,
  after Kiseki boots, after `kiseki-cli bootloader`, after a reset; while
  the wrong-crystal image of test 108 runs (refusing, LED fast); while
  that image is built with `--config-node 'firmware { watchdog #true }'` (refuse, IWDG reset,
  refuse: a reset loop); and while the `watchdog-test` image of test 110
  is hung and resetting.
- **Expected:** every heater and fan output off in every phase (HE3,
  FAN4 and FAN5 too); every EN at 3.3 V, every STEP at 0 V, MOTOR3 EN
  (PA0) included. No glitch visible on a meter during the reset loop
  (the board's pull-downs hold the gates across each reset; a scope on
  BED-OUT's gate, if available, shows no pulse).

## 112. H723: ADC against known resistors

- [ ] **Closes:** ADC3 bring-up by register (12-bit resolution,
  247.5-cycle sampling, calibration; register facts confirmed against
  ST's CMSIS/LL sources, behaviour not yet on hardware), channel numbers
  of PF3..PF7, the conversion sequencer (`kiseki_fw_support::adc_seq`).
- **Do:** fit 1 kΩ, 4.7 kΩ, 10 kΩ and 100 kΩ 1 % resistors in turn on TB,
  T0, T1, T2 (and T3: not reported, only check nothing breaks); read the
  thermal report raw sums (`kiseki-cli` thermal monitor or `call`), open
  input and shorted input too. Each channel gets a different resistor at
  the same time once (TB 1 kΩ, T0 4.7 kΩ, T1 10 kΩ, T2 100 kΩ).
- **Expected:** raw = 16 x 4095 x R / (R + 4700) within 1 % (each channel
  its own resistor: confirms the channel order TB, T0, T1, T2 and that no
  channel reads its neighbour); open input near full scale, short near 0;
  no `SensorStale`. A boot log line `ADC3 did not come up` or `ADC3 out
  of service`, or all readings stuck: stop; bean.

## 113. H723: heater and fan output polarity

- [ ] **Closes:** the active-high heater and fan gates on the H723 build
  (board file, test 74 Expected).
- **Requires:** tests 110 (a) and 111 passed.
- **Do:** with a `--config-node 'firmware { watchdog #true }'` image (test 110 established it;
  only if 110 (c) showed the IWDG survives into Katapult, use
  `--config-node 'heat-without-watchdog #true'` instead, operator present), connect a
  12 V lamp or a resistor load (not a heater) to each of BED-OUT,
  HE0..HE2 and a fan to FAN0..FAN3 in turn; configure the heater with a
  short command (and the printer config flag the image needs) and the fan
  with a duty; then stop. Then, with a lamp-load heater on under a
  thermistor channel (a 100 kΩ resistor in place of the thermistor),
  unplug that resistor.
- **Expected:** each output switches on when commanded and off at the
  deadline, on `halt`, on USB unplug and on reboot into Katapult. The
  unplugged resistor (open input, out of range) turns the lamp-load
  heater off with a sensor fault (the nearest end-to-end check of the H7
  ADC path; ADC3 out of service cannot be injected).

## 114. H723: clock sync quality

- [ ] **Closes:** the 8 MHz device tick on TIM2 from the 400 MHz tree.
- **Do:** `kiseki-cli --serial <dev> clock` for 10 minutes (covers one
  32-bit tick wrap at 537 s).
- **Expected:** rate within the crystal tolerance (a few tens of ppm),
  residual jitter comparable to the SKR Mini (bean data), no step at the
  wrap.

## 115. H723: inputs

- [ ] **Closes:** the input table on the H7 (DIAG0..DIAG7, PWR-DET,
  SENSOR, header pins).
- **Do:** configure DIAG0..DIAG7, PWR-DET and SENSOR as inputs
  (`kiseki/input/cfg`), toggle each with a switch to GND (DIAG*,
  PWR-DET) or the probe port signal (SENSOR, optocoupler), read them.
- **Expected:** each reads the switch state with the board's pull-ups;
  SENSOR high while the probe output sources current; no other input
  changes.

## Octopus V1.1 H723 step output (116-121)

Firmware as for 106-115 (all 8 sockets are motors; bean ksk-kv0j). Run
after 115. Driver modules (TMC2209 in step/dir mode, current set on the
module's potentiometer: no driver configuration over the socket lines,
ksk-4jsr) only from 118 on; 116 and 117 with empty sockets.

## 116. H723: each socket's ENABLE polarity and idle levels

- [ ] **Closes:** ENABLE polarity per socket (board file: all active low,
  10K pull-ups R1/R3/R6/R5/R9/R10/R14/R13 from the F446 schematic only),
  ENABLE pins on ports A, C, D, E, F, G driven individually.
- **Do:** empty sockets. For MOTOR0..MOTOR7: measure EN at the socket
  (3.3 V = released) after boot, then `kiseki/motor/enable` on, measure,
  off, measure. Also STEP and DIR at each socket.
- **Expected:** EN 3.3 V at boot and after off, 0 V while enabled, only
  the addressed socket changes; STEP at 0 V; DIR at its reset level until
  the first move.

## 117. H723: step pulse width and spacing per port on the analyser

- [ ] **Closes:** multi-port slots (`step::emit`), the settle read-back
  (`chip::settle_gpio`), widths by construction on every port.
- **Equipment:** logic analyser >= 24 MS/s (100 MS/s better) on the 8 STEP
  pins (PF13, PG0, PF11, PG4, PF9, PC13, PE2, PE6) and 2 DIR pins on
  different ports (PF12 MOTOR0, PE3 MOTOR6 or as the board file says),
  empty sockets.
- **Do:** enable all 8 motors; stream a constant-velocity move at 16 steps
  per tick on all 8 (320 000 steps/s) and one with one motor at 16 and the
  others at 1; reverse once.
- **Expected:** every STEP high >= 250 ns and low >= 250 ns on every port
  (expected about 0.4..0.6 us each); pins on one port switch together,
  ports at most a few hundred ns apart within an edge; each motor's pulse
  count per tick equals the sample; the first STEP edge after a DIR
  change >= 250 ns after the DIR edge on every port (DIR setup); DIR
  changes >= 250 ns after the last STEP edge (DIR hold).

## 118. H723: tick cost and lateness at 8 motors x 16

- [ ] **Closes:** the H7 column of the whole-interrupt budget
  (`docs/motion.md`), the 16-step limit (upper-end estimates, with the
  settle DSB).
- **Do:** as 117, 8 motors at 16 steps per tick for 10 s, read the boot
  log's tick cost line (`tick_cost_max`, lateness, overruns) and toggle a
  spare pin around the interrupt on the scope.
- **Expected:** worst motion-interrupt time <= 40 us (320 device ticks);
  no `Late` fault; lateness within a few us; 8 streams at that rate over
  USB FS keep credit (no underrun, no `QueueFull`: the simulator test uses
  a virtual link, not a USB-FS bandwidth model). If more, lower
  `H7_SLOT_COST` (kiseki_fw_support::step) to match the measured slot and
  rebuild; if far less, record the measured slot and consider raising
  (rule: the worst-case estimate, or the measured worst case, must fit
  the slot budget).

## 119. H723: 8 motors at the limit with modules

- [ ] **Closes:** socket motors end to end without a driver bus (not
  gated, enable and stream start accepted), DIR/STEP on 4 ports with real
  drivers.
- **Do:** TMC2209 modules in step/dir mode, current set low on the
  potentiometer, motors unloaded; run all 8 at 16 steps per tick (at 16
  microsteps about 106 rev/s is too fast for a real motor: use the
  printer limit the planner gives, then one motor at the limit unloaded
  at 256 microsteps); reverse.
- **Expected:** every motor turns the commanded distance (mark and
  compare); no lost steps at reversal.

## 120. H723: PA14 as MOTOR7 DIR (SWD lost)

- [ ] **Closes:** the deliberate SWCLK use (board file `shared`
  MOTOR7-DIR-SWCLK) and `unused-motors` in the `firmware` node.
- **Do:** (a) default image: connect an SWD probe, try to attach after
  boot; move MOTOR7 both ways. (b) `--config-node 'firmware { unused-motors "MOTOR7"; status-pin "<free pin>" }'`: attach SWD while running; identify;
  bring up a config with steppers on MOTOR0..MOTOR6 and move each, then
  one that puts a stepper on MOTOR7.
- **Expected:** (a) no attach after init (connect under reset still
  works), MOTOR7 DIR follows the move; (b) attach works, identify reports
  8 motors with motor 7 unavailable (`unavailable_motors` = 0x80),
  socket 7 EN stays 3.3 V, each of MOTOR0..MOTOR6 moves the socket the
  config names (indices unchanged), the MOTOR7 config is refused at
  bring-up naming MOTOR7 and `unused-motors`.
  The image of (b) is built with `--config-node 'firmware { unused-motors "MOTOR7" }'`, so a config that
  does not derive it (a `firmware { unused-motors "MOTOR7" }` node) is refused
  by the build-hash check before the host sees the unavailable motor: for the
  config that puts a stepper on MOTOR7, run `kiseki-cli --config ...
  --allow-firmware-mismatch machine` (WARNING with both hashes, then the
  `unused-motors` refusal naming MOTOR7); the configs for MOTOR0..MOTOR6 carry
  the `unused-motors` in their `firmware` node and use the config's image.

## 121. H723: DIR setup across ports at the first move after boot

- [ ] **Closes:** DIR set once from `None` on every port before the first
  pulse.
- **Do:** analyser on all DIR and STEP pins; first move after boot on all
  8 motors, half of them negative.
- **Expected:** every changed DIR edge precedes the first STEP edge of the
  tick by >= 250 ns.

## Octopus V1.1 H723 socket lines (122-131)

Run after 121. Modules in UART mode (fw/README "Octopus V1.1 H723"); bean
ksk-4jsr.

## 122. Octopus H723: TMC2209 modules answer on each of the 8 socket lines

- [ ] **Closes:** ksk-4jsr (socket lines, address 0, PDN_UART position).
- **Setup:** a TMC2209 module in every socket, jumpers in UART mode (fw/README
  "Octopus V1.1 H723"), MS jumpers off, motor power on. Default H723 image.
- **Do:** for each motor 0..7: `$CLI driver attach <m>`, `$CLI driver read <m>
  IOIN`, `$CLI driver read <m> IFCNT`, `$CLI driver read <m> GCONF`.
- **Expected:** every attach `Ok`; IOIN VERSION 0x21; IFCNT a number; GCONF
  the reset value. A failure on one socket only: its jumpers or module.

## 123. Octopus H723: UART current vs VREF

- [ ] **Closes:** ksk-4jsr (VREF-vs-UART precedence, `I_scale_analog = 0`).
- **Do:** set a module's VREF potentiometer to a low current; bring up a config
  with `run-current 0.8` on that socket; measure the coil current (clamp or
  sense-resistor voltage) at standstill and moving; turn the potentiometer.
- **Expected:** the current matches 0.8 A within the datasheet tolerance and does
  not follow the potentiometer once configured; GCONF reads I_scale_analog 0.

## 124. Octopus H723: socket line bit timing on the analyser, with motion running

- [ ] **Closes:** the software UART timing argument (docs/tmc2209.md "Socket
  lines").
- **Do:** analyser on PC4 (MOTOR0 line) and a STEP pin. Socket jobs are refused
  while a motor moves, so: (a) `driver read 0 IOIN` in a loop while idle; (b)
  start a long move on MOTOR1 and issue `driver read 0 IOIN` during it; (c)
  measure the masked window: STEP bursts of a move started right after a read.
- **Expected:** (a) bits 8.68 us +- 0.4 us from each start edge, no gaps inside
  a byte, gaps between request bytes < 50 us, the reply sampled cleanly
  (no `Bus`/`NoReply` over 1000 reads); (b) `MotorActive`, no bytes on PC4
  while MOTOR1 steps; (c) no `Late` fault; motion tick lateness
  (the firmware's 10 s tick-stats log) <= 1.5 ms only around reads.

## 125. Octopus H723: a non-UART stepstick or SPI module is left undisturbed

- [ ] **Closes:** idle lines as inputs with pull-up; only attached sockets driven.
- **Do:** a plain stepstick (A4988/DRV8825) in STEP/DIR jumpering in socket 2,
  config `driver "plain"` there; another socket in SPI jumpering with no module
  config. Scope DRIVER2_CS and that socket's CS during bring-up and a print.
  Do **not** attach these sockets: an attach makes the firmware drive the line
  push-pull, with no series resistor, against whatever the module or jumpers
  put on it. The error path (`BadEcho`) is covered by 126 (c) instead, which
  first checks the pin with the module out.
- **Expected:** both lines stay high (pull-up), never driven during bring-up or
  the print; socket 2 motor moves ungated with its VREF current.

## 126. Octopus H723: error path with a module removed or unpowered

- [ ] **Closes:** bring-up error naming the socket.
- **Do:** (a) remove the module from a socket the config names as `tmc2209`;
  (b) refit it, motor power off (USB only); (c) jumpers in SPI mode: first,
  board unpowered and module out, measure DRIVERn_CS to GND and 3.3 V
  (expect only the jumper path, no low-impedance source), then fit a cheap
  module and run it.
- **Expected:** bring-up fails with "the module in socket MOTORn does not answer
  ... motor supply ..." for (a) and (b), and a `BadEcho` or no-answer message
  for (c); no motor enabled in any case.

## 127. Octopus H723: clock sync across socket reads

- [ ] **Closes:** TIM2 timebase claim (masked windows lose no ticks).
- **Do:** with a module in socket 0, `$CLI driver read 0 IOIN` 1000 times while
  the CLI logs the clock model residual and drift.
- **Expected:** no residual step or drift change at reads; residual as in 114.

## 128. Octopus H723: USB under a socket read loop

- [ ] **Closes:** USB tolerance of the masked window (OTG FS NAKs meanwhile).
- **Do:** run a 1000-read loop on socket 0, interleaved with other host requests
  (`identify`, input reads), and run `lsusb -v` on the device (control
  transfers) during the loop.
- **Expected:** no disconnect, no CDC errors, every request answered.

## 129. Octopus H723: socket reads refused while a group is armed

- [ ] **Closes:** the quiet precondition (`Device::socket_quiet`) on hardware.
- **Do:** start a homing move on an axis whose endstop is on the Octopus and,
  while it runs (or with a group joined by hand), `$CLI driver read 0 IOIN`.
- **Expected:** the read fails with the "Busy ... stop group" error; no bytes
  on PC4 (analyser); the homing stop is unaffected; after homing the read
  succeeds.

## 130. Octopus H723: idle line level against a fitted module

- [ ] **Closes:** idle lines held high by the MCU pull-up against PDN_UART.
- **Do:** a TMC2209 module fitted in UART jumpering, idle, scope DRIVER0_CS;
  then capture the release edge at the end of a request (trigger on it).
- **Expected:** idle level a clean logic high (well above V_IH) despite the
  module's PDN_UART input circuit; no glitch or low pulse at release.

## 131. Octopus H723: worst masked window measured

- [ ] **Closes:** the 1.41 ms bound (`Timing::masked_read_ticks`).
- **Do:** no module in socket 0 (NoReply path, the longest wait), attach it by
  hand only after the 126 (c) pin check, run 100 reads, and read the motion
  tick's entry-lateness statistics (10 s tick-stats log) or toggle a spare
  GPIO around the masked section in a debug build.
- **Expected:** worst masked window <= 1.41 ms; tick lateness <= 1.5 ms only
  around reads.

## 132. Trident: bring-up of the two-device example config

**Image:** the config's image per device: `cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device main` for the Octopus and `--device tool` for the EBB36 (one image per device) (Common setup).

- [ ] **Closes:** `configs/printers/trident-octopus-ebb36.kdl` on a real Trident (ksk-ximf).
- **Equipment:** Voron Trident with Octopus V1.1 H723 (USB) and EBB36 CAN V1.2
  on a USB-CAN adapter (`can0`, 1 Mbit/s), motor power on, heaters unplugged.
- **Do:** fill in both device ids; `kiseki-cli --config ... config`, then
  `kiseki-cli --config ... machine` (bring-up) and quit it. With the machine
  NOT running (it owns the devices), one device at a time:
  `kiseki-cli --serial <octopus> driver read MOTOR0` .. `MOTOR4`, and
  `kiseki-cli --can can0 --id <ebb36> driver read E` (single-device
  commands; check `kiseki-cli --help` for the exact flags of the build).
- **Expected:** both devices found; five socket TMC2209s attach and verify;
  the EBB36 TMC2209 answers; no config errors.

## 133. Trident: endstops, directions and cross-device X homing

**Image:** the config's image per device: `cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device main` for the Octopus and `--device tool` for the EBB36 (one image per device) (Common setup).

- [ ] **Closes:** the VERIFY items for endstops, `invert-direction` and the A/B
  assignment; X homing on the toolhead switch stopping the Octopus's motors.
- **Do:** in `kiseki-cli --config ... machine`: `endstops` with each switch
  open and pressed (X on EBB36 PB6, Y on DIAG1, probe on Probe.1); `move`
  each axis a few mm (check `status` for the unit syntax) and watch the
  direction; `home x`, `home y` with a hand on the power switch; repeat
  `home x` 10 times, noting the "stop latency" printed by each and the
  position at which the head ends up after each (ruler or dial gauge).
- **Expected:** open reads "open", pressed "TRIGGERED"; + moves the head
  right/back and the bed down; the printed relayed stop latency is within
  the "1 to 3 ms typical" of docs/triggered-stops.md (no hard bound; note
  the maximum); the repeat spread of the end position is below one full
  step (0.2 mm at 200 steps and 40 mm per rotation).

## 134. Trident: Z homing on the toolhead probe with three Z motors

**Image:** the config's image per device: `cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device main` for the Octopus and `--device tool` for the EBB36 (one image per device) (Common setup).

- [ ] **Closes:** three Z motors moving and stopping together on a CAN-side probe.
- **Do:** level the bed by hand first (no Z tilt, ksk-o3tw); in the machine
  REPL `home x`, `home y`, `home z` at bed centre, 10 times; mark each lead
  screw's coupler and compare before and after the 10 homes.
- **Expected:** no relative drift of the three couplers across the homes
  (the motors stop on near-identical ticks; the per-motor stop ticks in the
  stop report, when printed, agree within one motion tick); Z repeat spread
  below 0.02 mm; probe polarity as configured.

## 135. Trident: bed through the SSR, hotend on the EBB36

**Image:** the config's image per device: `cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device main` for the Octopus and `--device tool` for the EBB36 (one image per device) (Common setup).

- [ ] **Closes:** the BED-OUT -> SSR wiring, the 1 s PWM period on mains, and
  the hotend/thermistor VERIFY items.
- **Equipment:** heaters start DISCONNECTED (queue convention): first check
  the thermistor readings cold, then connect the heaters, with the bed
  pad's thermal fuse fitted and the SSR rated for it.
- **Do:** in `kiseki-cli --config ... machine`: `temps` (cold readings), then
  `heat bed 60`, `heat hotend 200`; meter the SSR input; watch `temps`;
  pull the CAN cable while the hotend heats.
- **Expected:** cold readings near room temperature; SSR input switches about
  once per second; bed reaches 60 °C and holds within ±2 °C; hotend holds
  its target; with CAN pulled the EBB36 shuts its heater off within the
  host-loss timeout (docs/thermal.md); no runaway or sensor fault is
  reported during normal heating (the runaway monitor limits in
  docs/thermal.md are the pass/fail numbers for a deliberately
  unplugged thermistor: heater off and fault).

## 136. Trident at 32 microsteps: queued time on short arc moves

**Image:** the config's image per device: `cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device main` for the Octopus and `--device tool` for the EBB36 (one image per device) (Common setup).

- [ ] **Closes:** the corner floor of the segment-rate limit (ksk-7dhw) on
  a real Octopus H723 over USB: the simulator showed 64 queued segments
  covering only 76 ms without it.
- **Equipment:** the Trident with `configs/printers/trident-octopus-ebb36.kdl`
  (A/B at 32 microsteps), heaters disconnected, no filament
  (`allow-cold-extrusion` or no E moves); a G-code file of small circles
  made of 0.2 mm segments (or the slicer's arcs) at 50 to 150 mm/s.
- **Do:** `kiseki-cli --config ... print FILE` (or `gcode FILE`); read the
  per-device `min_buffered` and `below_guarantee` the CLI prints.
- **Expected:** no `QueueUnderrun`; Octopus least queued time at or above
  100 ms, `below_guarantee` 0; the motion is smooth (no stutter at
  segment joins).

## 137. Sensorless homing: DIAG jumpers and the DIAG input at rest

**Image:** the config's image per device: `cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device main` for the Octopus and `--device tool` for the EBB36 (one image per device) (Common setup).

- [ ] **Closes:** the DIAG route of `endstop stall=` (blt-mupm, ksk-mted):
  the board files' `diag` pins and jumpers (Octopus J16/J17, SKR X-DIAG),
  the polarity (DIAG active high, idle low through the 10K pull-up).
- **Equipment:** the Trident (`configs/printers/trident-octopus-ebb36.kdl`, jumpers
  MOTOR0-DIAG and MOTOR1-DIAG fitted, no switches on DIAG0/DIAG1), motor
  supply on; optionally a scope on DIAG0.
- **Do:** `machine`, then `endstops` with the motors enabled and still;
  then pull one jumper and read again; then `driver status` on MOTOR0.
- **Expected:** both DIAG inputs read not triggered at rest with the
  jumpers fitted (the module drives DIAG low; idle high would mean the
  jumper is missing and the board pull-up wins, or the module's DIAG is
  not push-pull: then homing refuses with "reads active at standstill");
  with a jumper pulled the input reads high (pull-up). Record what was
  seen.

## 138. Sensorless homing: SGTHRS tuning on the Trident

- [ ] **Closes:** the `threshold=80` VERIFY placeholders and the 50 mm/s
  homing speed of the Trident example; TCOOLTHRS at half the homing speed.
- **Equipment:** the Trident, head in the middle, hand on the power switch;
  start with a LOW threshold (e.g. 40: less sensitive) so a missed stall
  is the failure mode, not a false one.
- **Do:** `home x`; raise `threshold` in steps of 10 until X stops at the
  end on the first contact without a loud knock; note the value; then raise
  it until homing fails with "before the move reached its speed" or stops
  mid-travel (too sensitive); set the final value between the two
  (datasheet 11.2: check 75 % to 150 % of the speed). Repeat for Y. Then
  home ten times each and record `position` repeatability with a dial
  indicator or by jogging to a fixed mark.
- **Expected:** a window of working thresholds. Record the spread of the
  ten homed positions per axis: the expectation (to be measured, not a
  design guarantee) is under one full step, 0.2 mm at 40 mm / 200 steps;
  StallGuard reports a stall within up to four full steps of rotor lag
  (datasheet 11.3), so up to about 0.8 mm is possible in principle, and a
  wide spread means the stall is detected at varying load. Record the
  window, the final value, the spread, the motor type and temperature.

## 139. Sensorless homing: SpreadCycle switch and restore keep the position

- [ ] **Closes:** the PROPOSED claim that releasing only the DIAG motor for
  the StealthChop switch (and back) does not move the head (the driver keeps
  its microstep counter; the rotor returns at enable).
- **Equipment:** the Trident (A/B `driver-mode "spreadcycle"`), a dial
  indicator on the X carriage.
- **Do:** home X and Y; jog to X 150 Y 150; note the indicator; `home y`
  (which releases B twice) and jog back to X 150 Y 150; repeat five times;
  then `driver status` on MOTOR0/1 (stealth flag clear = SpreadCycle).
- **Expected:** X reading unchanged within 0.02 mm after each Y homing;
  drivers back in SpreadCycle. A shift means the homed state of the other
  axis must be cleared after a switch (report it; bean).

## 140. Sensorless homing: false and missing stalls, DIAG pulse width

- [ ] **Closes:** the failure paths of sensorless homing on hardware and the
  unknown DIAG pulse width (the device samples DIAG every motion tick: 100 us on a G0 burst image at 10 kHz, 50 us on the H723).
- **Equipment:** the Trident; a scope or logic analyser on DIAG0.
- **Do:** (a) scope DIAG0 during `home x` and measure the stall pulse width
  and repetition; (b) set `threshold 1`, `home x`; (c) set `threshold 255`,
  `home x`; (d) start `home x` with the head 1 mm from the end; (e) pull
  the MOTOR0-DIAG jumper and `home x`.
- **Expected:** (a) pulses wider than the motion tick of the image under
  test (more than 100 us on the SKR, more than 50 us on the H723; a
  pulse of 50-100 us can be missed by a G0 burst image and does NOT pass
  there), or repeated while stalled (record both); (b) and (e) "no stall detected" after travel + 10 mm at
  most, belts skipping at the end meanwhile (keep it short: power switch);
  (c) "before the move reached its speed" twice, or a stop mid-travel
  (then it is a silent false home: note the position); (d) a back-off and a
  good home; after every failure the drivers are back in SpreadCycle.

## 141. Telemetry tap: no cost to the print on a Raspberry Pi 5

- [ ] **Closes:** the claim of `docs/monitor.md` ("Cost and isolation")
  that the tap costs the print nothing measurable: one short machine-lock
  hold per 50 ms with a client, nothing without (bean ksk-5pdk).
- **Equipment:** the Trident with its Raspberry Pi 5 host, a real print of
  at least 20 minutes with dense small moves (e.g. a gyroid infill test).
- **Do:** print the same file (a gyroid infill test, `gyroid-20min.gcode`,
  or the scaled `configs/printers/test-print.gcode` repeated to 20 minutes) twice
  with the same config: (a) `print FILE` with **no `--telemetry` at all**;
  (b) `print FILE --telemetry` with `kiseki-monitor` attached over ssh for
  the whole print and a second one with `--web` and a browser tab open
  (also request `/history?from=0&to=100000` once mid-print). Compare the
  end-of-job lines "least queued motion ... below the guarantee" per
  device, and in (b) the monitor's `dropped` count; read the last
  snapshot's `tap.hold_max_us` (the monitor's `--record` file, last
  `snap` line); note the Pi's load (`top`) during both.
- **Expected:** least queued motion per device within 5 ms between (a) and
  (b), 0 s below the guarantee in both; no `dropped` snapshots in (b) over
  ssh on a LAN; `tap.hold_max_us` under 500 on the Pi 5; the tap thread
  well under 5 % of one core.

## 142. Z tilt: direction of each Z motor's correction

- [ ] **Closes:** the sign convention of `z-tilt` on a real Trident (+
  correction = the motor's +Z = bed away from the nozzle at its screw) and
  the pivot order (bean ksk-o3tw).
- **Equipment:** the Trident, homed; a feeler gauge or paper; the
  operator at the printer with a hand on the e-stop / power switch (or
  `abort` ready), watching the nozzle-to-bed gap throughout.
- **Do:** `home`; `probe-at 30 5`, `probe-at 150 270`, `probe-at 270 5`
  and note the three heights; then in a scratch config set
  `max-iterations 1` and `max-correction 0.5` (the first motion is small
  even if the sign is wrong; first, with the motors released, turn one
  screw by at most 1/16 turn: 0.5 mm of an 8 mm lead screw (T8x8
  assumed, scale it for another lead), which needs about 0.3 mm at that
  screw, well under 0.5; a bigger turn is refused, which is safe but does
  not exercise the correction) and run `z-tilt`; read the printed round-1
  corrections and watch which screw turns which way.
- **Expected:** the motor nearest the highest probed point gets the
  largest positive correction and lowers the bed at its corner; the
  second pass's spread is smaller than the first. A wrong direction on one
  motor shows as that corner moving the wrong way (fix `invert-direction`
  first, homing would also be off).

## 143. Z tilt: convergence on the real bed, probe repeatability

- [ ] **Closes:** convergence within `tolerance 0.01` on a real bed and
  the probe's repeatability against `sample-tolerance 0.01`.
- **Equipment:** the Trident with its switch probe on the EBB36, bed at
  printing temperature (heat-soaked 10 min).
- **Do:** (a) `probe-at 150 150` ten times; (b) loosen nothing, turn one
  lead screw by hand about a quarter turn with the motors released, then
  `home; z-tilt`; (c) `z-tilt` again right after.
- **Expected:** (a) range of the ten heights at most 0.005 mm (half of
  `sample-tolerance`: two samples then agree within it; record it; if
  larger, raise `sample-tolerance` and `tolerance` together to twice the
  range); (b) "done after" 2 to 4 rounds, final spread at most 0.01 mm, the printed per-iteration
  heights shrinking each round; (c) round 0 already within tolerance
  ("already level, nothing moved") or one small round.

## 144. Z tilt: a deliberately mis-declared pivot

- [ ] **Closes:** the divergence detection and the undo on real hardware.
- **Equipment:** the Trident, homed, with a deliberate bed tilt that has a
  left/right component: the FRONT-LEFT screw turned a quarter turn by
  hand, motors released, then homed (a rear-screw tilt is along Y only,
  which swapped front pivots correct anyway, so the undo would not be
  exercised).
- **Do:** swap the X of `z-front-left` and `z-front-right` in a scratch
  copy of the config; `home; z-tilt`; then `probe-at` the three points.
- **Expected:** the run stops after the second probing pass with
  "diverging ... pivots are probably mis-declared ... undone", Z still
  homed; the three `probe-at` heights match the ones before the run within
  the probe repeatability (the undo restored the bed).


## 145. Bed mesh with the switch probe (Trident)

- [ ] **Closes:** the bed mesh measurement and Z compensation on a real bed,
  sign and probe offset included (ksk-lddy). The simulator shares the
  host's offset convention, so a sign or offset error is found only here:
  no compensated move goes below Z1 before steps 1 to 4 pass.
- **Equipment:** the Trident with its switch probe on the EBB36, bed at
  printing temperature (heat-soaked 10 min); a 1 mm feeler blade, paper; a
  flat steel block or stack of feeler blades about 2 mm thick, height
  measured with calipers, smaller than the probe's XY offset (the
  Trident's probe is 25 mm behind the nozzle: use about 15 mm square or
  less, so the nozzle is never over the block while the probe is, which
  would put the nozzle onto it). The operator stands at the printer with a hand
  on the e-stop / power switch for every move below Z5 and watches the
  gap. The REPL has no abort command and blocks while a `move` runs:
  Ctrl-C (once, outside a print job) halts every device with the heaters
  off and the motors kept enabled; the power switch or e-stop is the
  fallback.
- **Do (first use, in order; stop at the first mismatch):**
  1. *Probe offset sign, before any mesh.* `home`. Put the block flat on
     the bed with a pen mark on it at bed point B = X150 Y200. `move X150
     Y175 Z10` (nozzle at B minus `probe-offset y=25`: the probe is over
     B); `probe-at 150 175`. Then remove the block and `probe-at 150 175`
     again.
  2. *Measure.* `home; z-tilt; mesh calibrate; mesh show`. Note the grid
     point with the highest value (H) and the lowest (L) and their values
     (bed X/Y = nozzle X/Y for this check).
  3. *Readout at Z1 (full compensation, fade-start 1).* `move X<H> Y<H>
     Z5`, then `move Z1`, then `position`. Same for L.
  4. *Gap at Z1.* At H and at L (still at Z1) slide the 1 mm feeler blade
     under the nozzle.
  5. Only after 1 to 4 pass: `move Z0.2` at H, at L and at the centre,
     paper test at each (raise to Z1 between points).
  6. `mesh calibrate` again; a single-layer 0.2 mm square of 250 x 250 mm.
- **Expected:**
  1. With the block the height is the block's thickness (+-0.05 mm) above
     the bare-bed one. Near 0 with the block means the probe was not over
     the mark: the offset's sign or axis is wrong (fix `probe-offset`,
     re-run before anything else).
  2. 25 points, serpentine; range below `max-range 1` (a bed with more is
     refused and says so); the mesh is 0 at X150 Y150.
  3. `position` prints `logical Z1.0000` and a `motor - logical` equal to
     the mesh value printed by `mesh show` for that point, same sign (+
     at H: the motors raise the nozzle over the high spot; - at L), fade
     1.000.
  4. The 1 mm blade slides with the same light drag at H and at L. Tight
     at H (or loose at L) by about twice the mesh value means the sign is
     flipped: `mesh clear`, stop, report.
  5. Same paper drag at H, L and the centre.
  6. The two meshes agree point by point within twice `sample-tolerance`;
     the square's line width is uniform across the bed. VERIFY the region
     (`min 30 30`, `max 270 270`) keeps the probe on the bed and off the
     clips.

## 146. Bed mesh with the eddy probe by static readings (Ender 3)

- [ ] **Closes:** the eddy mesh by stationary calibrated readings, sign and
  coil offset included (ksk-lddy).
- **Equipment:** the Ender 3 with the LDC1612 coil, calibrated
  (`eddy-probe-calibrate`) at printing temperature; a 1 mm feeler blade, paper;
  a flat steel shim 1 to 2 mm thick (calipered). Operator at the e-stop
  for every move below Z5, as in 145 (Ctrl-C halts; the REPL has no abort).
- **Do (first use, in order; stop at the first mismatch):**
  1. *Coil offset, before any mesh.* `home`; `move X117.5 Y117.5 Z2.5`
     (the nozzle at the homing point, the coil at that plus `offset`;
     with `offset x=0 y=0` both over the same point); `eddy-probe` and note the
     height. Lay the shim on the bed directly under the coil (at nozzle
     X/Y plus `offset`); `eddy-probe` again. Move it to under the nozzle if the
     offset is non-zero; `eddy-probe` again.
  2. `mesh calibrate; mesh show` twice; note H and L as in 145.
  3. and 4. Exactly as 145 steps 3 and 4 (Z1, `position`, 1 mm blade at
     H and at L).
  5. Only then `move Z0.2` at H, L and the centre with paper.
- **Expected:** 1. The reading drops by the shim's thickness (+-0.05 mm)
  only with the shim under the coil point; a drop with it under the
  nozzle instead (non-zero offset) means `offset` is wrong. 2. Every
  reading numeric (no FAR, no errors); the two meshes agree within twice
  `sample-tolerance 0.01` (record the worst; if larger, raise
  `sample-tolerance`); range below `max-range`; after `mesh calibrate`
  `position` shows logical Z2.5 (applying does not change the logical
  position; the motors move by the mesh times the fade there). 3. to 5.
  As 145. A point with no metal under the coil (move the region off the
  sheet in a scratch config) stops the run with "reads far" and applies
  nothing.

## 147. Bed mesh: fade and a full print

- [ ] **Closes:** the fade and the compensation's effect on print quality
  and timing (ksk-lddy).
- **Requires:** 145 (Trident) or 146 (Ender 3) passed on that printer,
  steps 1 to 5.
- **Equipment:** that printer, a 20 mm calibration cube.
- **Do:** start G-code `G28` (Trident: `Z_TILT_ADJUST`), `G29`; print the
  cube in a corner of the mesh; watch Z during the first 10 mm.
- **Expected:** the Z motors move under the first layers and stop
  following the bed by Z10 (fade-end); no "below the guarantee" warning
  in the summary; the cube's bottom layers have even squish; top surfaces
  are flat (no mesh imprint above the fade).

## 148. Cold boot enumerates; idle tick cost and typical value (ksk-2823)

- [ ] **Closes:** ksk-2823 (idle cost), ksk-sta8 (re-run of #17).
- **Equipment:** USB to the host; debug probe for the defmt log (optional
  for (a)); logic analyser for (d) (#13 setup). Nothing configured: no
  printer config, motor power (VM) off except for (d).
- **Build:** the default release build, opt-level 2 (user decision
  2026-11-28); figures from an `"s"` or level-3 build are not comparable.
- **Do:** (a) power the board off, flash the default image
  (`cargo build-fw btt-skr-mini-e3-v3.0 --board`, Katapult as in #17, or
  `probe-rs run --chip STM32G0B1RE target/thumbv6m-none-eabi/release/kiseki-fw-stm32`),
  power on cold; `$CLI --serial $DEV identify`. (b) leave it idle 30 s
  with the log attached. (c) with the probe attached, halt and resume the
  core 10 times (`probe-rs attach ...`, Ctrl-C / reattach, or a debugger
  breakpoint in `SysTick`), then `$CLI --serial $DEV identify` again.
  (d) re-run #13 (pulse widths, DIR setup) on this build.
- **Expected:** (a) the board enumerates within a few seconds and
  `identify` answers with no `fault reported: ... TickOverrun` line; status
  LED not in the triple-flash pattern. (b) boot log
  `flash: FLASH_ACR ... (latency 2, prefetch true, I-cache true, I-cache
  reset false)`; every 10 s `motion tick cost max N typical T device ticks
  (period 400), max entry lateness ..., longest Device::handle ...` with N
  well below 350 (the guard's per-tick budget) and T the idle cost:
  record both in ksk-2823. (c) no trip (TIM2 is frozen in a debug halt;
  pending SysTick is not a criterion) and N not inflated by the halts.
  (d) #13's pulse-width and setup figures hold (they are timed on TIM2, not
  by instruction count).
- **Profile (optional):** `cargo build-fw btt-skr-mini-e3-v3.0 --board --features tick-profile`
  logs every 10 s each phase's max and typical cost (`tick-profile entry:`,
  `pins`, `motion`, `groups`, `reports`, `chore`, `stats`; since ksk-2v2n,
  the per-housekeeping-item costs are in the always-on `tick split` line,
  #151); record them in ksk-2823.
- **Stack (optional):** record the `SysTick` frame from the disassembly
  (`fw/README.md` "Stack"); once ksk-jtlj adds a high-water readout,
  record it here.

## 149. Overrun guard: a deliberately slow tick trips it, USB stays up (ksk-2823)

- [ ] **Closes:** ksk-2823 (guard on hardware), user requirement "USB must
  always come up" (docs/decisions.md, 2026-11-28).
- **Equipment:** USB to the host; debug probe for the log (optional);
  meter on a heater MOSFET gate and a driver EN. **No printer config, no
  motor, heater or fan configured; motor power (VM) off**, so nothing can
  be energised while a meter is on a gate.
- **Do:** flash the slow-tick image
  (`cargo build-fw btt-skr-mini-e3-v3.0 --board --features slow-tick-test`, then
  Katapult as in #17 or `probe-rs run --chip STM32G0B1RE target/thumbv6m-none-eabi/release/kiseki-fw-stm32`);
  wait 10 s; then, in this order:
  `$CLI --serial $DEV identify`; `$CLI --serial $DEV motor enable 0`;
  `$CLI --serial $DEV driver attach 0`; `$CLI --serial $DEV clear-fault`;
  `$CLI --serial $DEV identify`; `$CLI --serial $DEV bootloader`; flash
  the default image back.
- **Expected:** USB enumerates (the slowing starts 5 s after boot). At
  5 s the log shows `motion tick over budget (8 in a row or the 64-tick
  window above 7/8; last N device ticks, period 400): TickOverrun ...`
  with N about 800-850 (the body spins to two periods from entry; the cost
  is read again after the lock), and then every 10 s `motion tick overrun
  guard tripped (TickOverrun) ...`. The status LED switches to three
  100 ms flashes per second. Both gates stay inactive throughout. The
  first `identify` answers and prints
  `fault reported: Fault { source: System, code: TickOverrun, severity: Shutdown, ... }`
  (the fault goes out with the first reply after the trip; a later
  `identify` does not print it again). `motor enable 0` and `driver
  attach 0` fail with an error naming `Faulted` (refused at the source); `clear-fault` prints
  `no fault was latched` (latched until reset; it clears nothing); the
  second `identify` answers (the LED is the lasting sign of the trip);
  `bootloader` is accepted and Katapult enumerates. With
  `--config-node 'firmware { watchdog #true }'` the board keeps running (no IWDG reset: the
  supervisor still sees motion ticks and feeds it).

## 150. Tick cost with four motors streaming (ksk-2823)

- [ ] **Closes:** ksk-2823 (cost under motion), feeds #73.
- **Equipment:** as #13 and #73: all four drivers configured (VM on,
  `driver setup` per motor as in the common setup), motors or no motors.
- **Build:** `cargo build-fw btt-skr-mini-e3-v3.0 --board --features tick-profile`
  (opt-level 2, the default since 2026-11-28); figures from an `"s"` or
  level-3 build are not comparable.
- **Do:** stream all four motors at their step limit (#73's command) for
  30 s while the host polls (`$CLI --serial $DEV identify` in a loop, as
  in #73), so `Device::handle` holds the lock often and SysTick enters
  late.
- **Expected:** no `TickOverrun` (no triple-flash LED, no
  `motion tick over budget` log line, the stream completes); the 10 s log
  line shows `motion tick cost max` (data; #73's pass rule is the
  typical tick <= 350 with no fault, no lost tick and the guard not
  tripped) and `longest Device::handle`:
  record max, typical, max entry lateness, longest `Device::handle` and
  the per-phase profile in ksk-2823. If the guard trips here, the step
  limit or the tick rate must come down.

## 151. Split tick: idle and per-item cost, entry lateness by site (ksk-2v2n)

- [ ] **Closes:** ksk-2v2n (idle target, lateness cause).
- **Equipment:** USB to the host; debug probe attached for the defmt log
  (`probe-rs run`). **No printer config, motor power (VM) off**, nothing
  configured.
- **Build:** both, opt-level 2: the default image
  (`cargo build-fw btt-skr-mini-e3-v3.0 --board`) and the profile image
  (`CARGO_TARGET_DIR=target-profile cargo build-fw btt-skr-mini-e3-v3.0 --board --features tick-profile`,
  ELF under `fw/target-profile/thumbv6m-none-eabi/release/`).
- **Do:** (a) default image: boot, `$CLI --serial $DEV identify`, leave it
  idle 60 s with the log attached; then 30 s with
  `while :; do $CLI --serial $DEV identify; done` running. (b) the same
  with the profile image.
- **Expected:** every 10 s three lines. `motion tick cost max N typical T`:
  idle T at most about 60 (15 % of 400; before ksk-2v2n 183) and N well
  below 350. `tick split max/typical: fast F/f, thermal ..., credits ...,
  host-watch ..., sensors ..., eddy-probe-flush ..., board ...`: record every
  pair; the thermal max (a report tick) is the worst housekeeping item.
  `max entry lateness L device ticks (site S), ...; lock hold max: ...`:
  record L, S and every hold. With defmt-rtt no longer blocking
  (`disable-blocking-mode`), L should stay below about one motion tick (400 device ticks = 50 us at 20 kHz; 800 on a G0 burst image at 10 kHz);
  if it is still in the milliseconds, S names the thread-mode site that
  was marked at that entry (`unmarked` = executor, an interrupt handler,
  an unmarked log line or embassy internals) and the per-site holds show
  whether the device lock was it. Record in ksk-2v2n. (b) the profile's
  per-phase figures, fast path (`pins`..`reports`) under about 30.
- **Notes:** the image never blocks on RTT (`disable-blocking-mode`), so
  under load a defmt line may be dropped; that is expected and no safety
  path depends on a log line (trips and faults reach the host over the
  protocol and the LED). L and the `log` site are meaningful only with the
  probe attached (the blocking-mode cause is what is being tested). The
  site is the one marked at SysTick entry, a hint and not proof of the
  cause. Lock holds are measured inside the critical section since the
  ksk-2v2n fix round; before it they included the motion tick that ran
  as the lock was released.
- **Observed** (2026-11-28, branch ticksplit before the fix round, SKR
  Mini, G0B1, default image, nothing configured): tick typical 76, max
  197 of 400; fast path typical 32; thermal slot typical 65, max 149;
  credits 20; host-watch 15 (125 max once, at host loss); sensors 8;
  eddy-probe-flush 16; board 13. Max entry lateness 1989 at site `log`. Lock
  holds up to: usb-handle 211, driver-bus 217, probe 192, supervisor 167
  (each the motion tick's own maximum plus the actual hold: measured
  outside the critical section then). Fix round: the thermal slot idles
  with every output off (expected about the board slot's 13 typical) and
  holds are measured inside the lock; re-run (a) on the fix-round image
  and record again. Still open: the `log` lateness (about 250 us).

## 152. Split tick: four motors streaming, heater PWM edges (ksk-2v2n)

- [ ] **Closes:** ksk-2v2n (cost under motion, PWM resolution).
- **Equipment:** as #150 (VM on, four drivers configured) for (a); for
  (b) a logic analyser on a fan output with **VM and the heater supply
  off** (only the fan pin's logic level is observed, no load).
- **Build:** the profile image of #151. For (b), which runs a config,
  build it from the config: `cargo build-fw configs/printers/ender3-skr-mini.kdl
  --device main --features tick-profile`, and run (b) with
  `--allow-firmware-mismatch` (a cargo feature is part of the build hash).
- **Do:** (a) #150's stream at the step limit for 30 s with the host
  polling. (b) after (a), VM and the heater supply off, **no fan
  connected** unless the fan rail is off too (as #149): start a 3 s
  capture on FAN0 and run
  `$CLI --config configs/printers/ender3-skr-mini.kdl --allow-firmware-mismatch machine "fan part 0.5; sleep 2"`
  (`part` = `main:FAN0`, fan 0; bring-up configures the heaters but
  nothing heats them).
- **Expected:** (a) no `TickOverrun`; `motion tick cost max` at most
  about 200 (50 % target; #150's limit 320) and the fast-path max from
  the `tick split` line: record both in ksk-2v2n. (b) 100 Hz with every
  edge on a 200 us grid (thermal slot every 4th motion tick; was 50 us);
  single periods may differ by one 200 us step, but the mean duty over
  the capture (100 periods) is 50 % within 0.1 % (the remainder is carried
  across periods, `thermal::Pwm`; it holds by construction, the capture
  checks the firmware does it).

## 153. Logger: log lines no longer delay the motion interrupt (ksk-z0tu)

- [ ] **Closes:** ksk-z0tu (hardware check).
- **Equipment:** USB to the host; debug probe attached; for (c) as #150
  (VM on, four drivers configured).
- **Build:** the default image (`cargo build-fw btt-skr-mini-e3-v3.0 --board`).
- **Do:** (a) probe attached: `cd fw && cargo run --release`, then
  `$CLI --serial $DEV identify`, idle 60 s with the log attached. (b)
  probe detached: flash, unplug the probe's SWD cable (or stop
  `probe-rs`), leave the board idle 60 s, then reattach
  (`probe-rs attach --chip STM32G0B1RE fw/target/thumbv6m-none-eabi/release/kiseki-fw-stm32`)
  and read the next 10 s lines (the max is held since the last line, so
  the first line after reattaching covers part of the detached time; read
  two). (c) probe attached: #150's stream of four motors at their step
  limit for 30 s with the host polling.
- **Expected:** every `max entry lateness L device ticks (site S)` line
  has L below one motion tick (400 device ticks, 50 us, at 20 kHz; 800, 100 us, on a G0 burst image) in (a), (b) and (c); site `log`
  is no longer the worst (before ksk-z0tu: 2897 at `log`). `log lines
  dropped` stays 0 in (a) and (c) unless the host read slowly; in (b) the
  lines written while nobody read are dropped and reported once by an
  `N log lines dropped (T since boot)` line after reattaching. Record L,
  S and the holds in ksk-z0tu.
- **Notes:** the logger masks interrupts for about 50 instructions per
  call (ownership and counters only); L above 400 here means another
  site, which S names.
- **Observed** (2026-11-28, first logger commit, SKR Mini, idle, probe
  attached; (a) only): max entry lateness 45-53 device ticks (was 2897
  at `log`), tick typical 62 max 199, `log lines dropped` 0, probe-rs
  decodes normally. (b) and (c) still owed.

## 154. Logger: flood the log, drop report (ksk-z0tu)

- [ ] **Closes:** ksk-z0tu (drop accounting on hardware).
- **Equipment:** USB to the host; debug probe attached. No printer
  config, VM off.
- **Build:** `CARGO_TARGET_DIR=target-flood cargo build-fw btt-skr-mini-e3-v3.0 --board --features log-flood-test`
  (ELF under `fw/target-flood/thumbv6m-none-eabi/release/`).
- **Do:** `cd fw && CARGO_TARGET_DIR=target-flood cargo run --release --features log-flood-test`;
  `$CLI --serial $DEV identify`; watch 30 s of the log.
- **Expected:** `log-flood-test: interrupt line N` about 400 times a
  second with no gaps while nothing else logs; every 10 s a burst of
  `log-flood-test: thread line i of a 200-line burst` after the
  statistics lines; whenever lines were lost (the ring full during the
  burst, or an interrupt line arriving while a thread line was being
  written) a line `N log lines dropped (T since boot)` follows the
  next line written, and the numbers in each burst plus the reported N
  account for every line (gaps in the `i` and interrupt sequence numbers
  sum to N, plus any report line that was itself dropped); T grows by
  each N; the lateness line's `log lines dropped`
  equals the latest T. No garbled or undecodable frame (probe-rs prints
  a decode error for a torn one). `max entry lateness` stays below 400,
  burst included. USB stays up (`identify` answers).
- **Notes:** the interrupt lines that land while a thread line is mid-way
  are dropped by design, so their sequence has gaps during a burst.


## 155. Interrupt priorities: read-back line, lateness idle and under USB traffic (ksk-dhie step 1)

- [ ] **Closes:** ksk-dhie step 1 gate (`docs/firmware-contexts-proposal.md`
  section 10).
- **Equipment:** SKR Mini E3 V3.0, USB to the host; debug probe attached
  for the defmt log. No printer config, VM off, nothing configured.
- **Build:** the default image (`cargo build-fw btt-skr-mini-e3-v3.0 --board`).
- **Do:** (a) `cd fw && cargo run --release`; read the boot log. (b)
  `$CLI --serial $DEV identify`, then idle 60 s with the log attached.
  (c) 30 s with `while :; do $CLI --serial $DEV identify; done` running.
- **Expected:** (a) two lines `interrupt priorities read back (boot,
  levels of 4): SysTick 0, NVIC lines 0..31 min 2 max 2 (0 not at 2;
  first None)` and, about 2 s later, the same with `after start`; no
  `InterruptPriority` error, LED normal. (b) and (c): every 10 s line
  `max entry lateness L device ticks (site S), ...; lock hold max: ...`
  has L at most the longest critical section in that window: the largest
  of the `lock hold max` figures (usb-handle dominates under (c)), plus a
  few device ticks of entry latency; L is no longer above the holds
  because of a HAL handler body (USB, TIM3). Under (c) L stays below 400
  (one motion tick). Record L, S and the holds against #151/#153 in
  ksk-dhie; L should not exceed the `usb-handle` hold by more than about
  20 device ticks.
- **Notes:** a mismatch (anything not at 2, or SysTick not at 0) latches
  `InterruptPriority` with the link up (LED four flashes then off);
  record the line and the fault's detail (`$CLI --serial $DEV identify`
  shows it). The H723 has the same line with `0..163`
  and `levels of 16` (not on hand: run with the Octopus when it is).
- **Observed** (2026-11-28, first ctx1 commit, before the fix round: boot
  check only, refusal on a mismatch; SKR Mini, default image): boot log
  `SysTick 0, NVIC lines 0..31 min 2 max 2 (0 not at 2)`; USB up after
  0.56 s; idle max entry lateness 43-45 device ticks (unchanged from
  #153), tick typical 62, max 199. Under host traffic (clock sync,
  identify) max entry lateness 1544-4728 device ticks at site
  `usb-handle`, with usb-handle lock holds of about 590-620, and a
  thermal slot of 442 device ticks whenever a host is connected: both
  pre-existing, not caused by this change, for steps 2-3 of the proposal.
  Still owed: (a) on the fix-round image (the `after start` line) and an
  L under (c) that matches the holds.

## 156. Boot checks lock out with the link up (ksk-naox)

- [ ] **Closes:** ksk-naox hardware check (each failed boot check runs
  locked out, reachable, no watchdog reset loop).
- **Equipment:** SKR Mini E3 V3.0 and, when on hand, the Octopus V1.1
  H723, USB to the host; VM off, nothing configured.
- **Build:** one image per fake, each with the IWDG on, from the top directory:
  `cargo build-fw btt-skr-mini-e3-v3.0 --board --config-node 'firmware { watchdog #true }' --features boot-crystal-test`
  (a), `--features boot-tick-clock-test` (b), `--features
  boot-after-test` (c); on the H723 also `--features
  boot-usb-supply-test` (d; H723 only: on the SKR it would never
  enumerate and need a double-tap of reset to recover; H723 builds:
  `cargo build-fw btt-octopus-v1.1-h723 --board --config-node 'firmware { watchdog #true }'
  --features ...`). Flash each through Katapult as usual. On the SKR
  (a) is the G0 crystal-start fallback (64 MHz PLL from HSI16).
- **Do:** per image: wait 10 s after power-up, then `$CLI --serial $DEV
  identify`, `$CLI --serial $DEV driver setup 0 --current 0.5`, then
  `$CLI --serial $DEV bootloader`; read the defmt log where a probe is
  attached. For (d) only watch the LED and `lsusb` for 10 s, then
  double-tap reset.
- **Expected:** (a)-(c): the log has `boot check failed: boot-...-test:
  ... faked as failed (BootCheck detail 0x0N......)` (N = 4, 5, 7) and
  `BootCheck latched: ... link up`; the board enumerates and stays up
  (no reset loop: identify's `reset_cause` after the run shows no
  `independent_watchdog`); the status LED shows five 100 ms flashes then
  100 ms off; identify prints `fault reported: Fault { ... code:
  BootCheck ... }` and `locked out until reset: <cause>` (only on the
  first identify after power-up: the boot-time report is sent once, and
  is re-sent only on a `ClearFault`, which machine bring-up sends;
  a later identify shows no fault line); driver setup is
  refused (`Faulted`); `bootloader` reaches Katapult. (a) on the H723
  also logs clock `HSI -> 400 MHz` and timer clock 200000000 Hz (the
  crystal-free fallback tree). (d): never enumerates, LED five flashes
  steadily for the whole 10 s (no reset loop: the pattern never
  restarts).
- **Notes:** a real failure of the same check gives the same states with
  the real cause (test 108 for the crystal).

## 157. EBB36: CAN on the crystal-free fallback clock (ksk-naox)

- [ ] **Closes:** ksk-naox CAN fallback check (a G0 CAN board whose
  crystal does not start still brings FDCAN up, locked out; and whether
  1 Mbit/s holds at HSI16 accuracy, which is ASSUMED, not read).
- **Equipment:** EBB36 CAN V1.2 on a USB-CAN adapter as `can0` at
  1 Mbit/s (set up as in test 50), `candump can0` in a second terminal;
  VM off, nothing configured.
- **Build:** `cargo build-fw btt-ebb36-v1.2 --board --config-node
  'firmware { watchdog #true }' --features boot-crystal-test`; flash through
  Katapult over CAN as usual.
- **Do:** wait 10 s, then `$CLI devices --can can0 --reset`, `$CLI --can
  can0 --id <toolhead id> identify`, `$CLI --can can0 --id <toolhead id>
  bootloader`; `ip -details -statistics link show can0` before and after.
  Repeat the identify 20 times; if possible once with the board warmed
  (heat gun on the MCU, about 60 C) and once cold.
- **Expected:** the node is discovered and identifies with `fault
  reported: ... BootCheck ...` (first identify) and `locked out until
  reset: ...`; `bootloader` reaches Katapult; LED five flashes then off.
  Record the error counters: none or a few error frames = HSI16 holds
  1 Mbit/s on this board; no discovery = it does not (record the
  temperature; bean for a slower fallback bit rate). Either way no reset
  loop (the LED pattern never restarts).

## 158. Tick cost after the core split (ksk-dhie step 2)

- [ ] **Closes:** ksk-dhie step 2 gate (tick cost within 10 % of `main`).
- **Equipment:** as #151 (SKR Mini E3 V3.0, USB, debug probe for the
  defmt log, no printer config, VM off, nothing configured).
- **Build:** the step-2 commit, both images as #151: `cargo build-fw
  btt-skr-mini-e3-v3.0 --board` and `CARGO_TARGET_DIR=target-profile cargo
  build-fw btt-skr-mini-e3-v3.0 --board --features tick-profile`.
- **Do:** as #151 (a) and (b): boot, `$CLI --serial $DEV identify`, idle
  60 s with the log attached, then 30 s with
  `while :; do $CLI --serial $DEV identify; done` running; the same with
  the profile image.
- **Expected:** idle `motion tick cost ... typical T` at most 68 (main:
  62), fast path `f` at most 36 (main: 33), `max` well below 350; every
  housekeeping slot within a few device ticks of main's (thermal 150/10,
  credits 19/19, host-watch 16/16, sensors 6/5, eddy-probe-flush 15/14, board
  15/10). With host traffic the thermal slot is no larger than idle (the
  report is serialised by the `link-work` site in thread mode, not in the
  tick); the `link-work` lock hold (one message per hold) shows that
  cost instead, at most one thermal report's serialisation. Profile image:
  `m-intake` and `h-intake` a few device ticks each. Record T, N, every
  split pair, the per-phase figures and the holds in ksk-dhie.
- **Notes:** the first step-2 build (before the tick-cost rework) measured
  idle typical 253-267, fast path 126, every H slot about +145 (proposal
  section 12 "Tick cost rework"); the expected figures come from QEMU
  instruction traces, not cycles (QEMU does not model M0+ timing).
- **Observed 2026-11-28 (branch head before the round-3 trims; SKR Mini
  G0B1, device ticks, period 400; main in brackets):** idle tick typical
  70-71 (62), max 226 (199); fast path 37/36 (35/33); thermal 175/21
  (150/10) idle, max 231 with host traffic (442); tick max with host
  traffic 283-384 (491); credits 18/18 (19/19); host-watch 26/26 (16/16),
  333 at host loss (124); sensors 17/17 (6/5); eddy-probe-flush 19/19 (15/14);
  board 20/16 (15/10). Lock holds under clock/identify traffic:
  usb-handle 666-694 (590-620), the log's "other" 306-353, which was the
  `link-work` site printed under the wrong label (fixed: the line now
  prints `link-work` and `other` separately). Idle +14 %: gate not met.
  Round 3 then: `link_work` serialises one message per lock hold
  (`Device::link_work_step`), M's idle check one load fewer (QEMU: idle
  fast path -7 instructions). Re-run (b) for the new figures.
- **Observed 2026-11-28 (branch tip `qqrvxwps`, tick-cost rework; SKR
  Mini G0B1, idle, device ticks, period 400; main in brackets): GATE
  PASSED.** Tick typical/max, host silent 52/204 (62/199); fast path
  max/typical 26-27/24-25 (35/33); thermal 164/13-16 (150/10); credits
  12/11 (19/19); host-watch 18/17, 346 at host loss (16/16, 124);
  sensors 10/9 (6/5); eddy-probe-flush 14/14 (15/14); board 16/11 (15/10);
  tick max with host traffic (clock, identify) 262-385 (491); lock holds
  with traffic usb-handle 656-684 (590-620), link-work 343-346; max entry
  lateness with traffic 1488-3033 (1544-4728). The review fix round
  after it leaves the idle paths of M and of the H slots unchanged; the
  coordinator re-measures before landing (gate: typical <= 71, fast path
  typical <= 36).


## 159. Credits with deferred link work under host traffic (ksk-dhie step 2)

- [ ] **Closes:** ksk-dhie step 2 (Credits serialised in thread mode,
  rebuilt from the state at send time).
- **Equipment:** as #151 (SKR Mini E3 V3.0, USB, debug probe for the
  defmt log), 12/24 V on for `driver setup`, no motor.
- **Build:** the step-2 commit, `cargo build-fw btt-skr-mini-e3-v3.0 --board`.
- **Do:** `$CLI --serial $DEV driver setup 0 --current 0.6`, then
  `$CLI --serial $DEV stream` three times, the second and third with
  `while :; do $CLI --serial $DEV identify; done` running in another
  shell (USB traffic delays `link_work`); then
  `$CLI --serial $DEV motor disable 0`.
- **Expected:** every run prints `streamed 201 segments, N checks, final
  position P (bit-exact)` with no fault (no `QueueUnderrun`) and no
  `tx_dropped` in the log; under traffic the same.
- **Notes:** in the simulator and fw-core tests a Credit is rebuilt from
  the ring fill when L sends it, and M decides "a Credit is due" against
  the free slots L last reported (`tests_schedule`). An earlier build of
  the branch sent H's stale snapshot, which could overwrite a newer
  enqueue acknowledgement; that came from the branch's own deferred
  sending and never existed on `main`. H also hands no second Credit
  while one is unsent, so a lagging `link_work` sends no more Credits
  than `main` (test `starved_link_work_sends_no_more_credits_than_firmware_order`);
  under traffic the log's Credit count per stream should not exceed
  `main`'s.

## 160. EBB36 at the size profile: boot, CAN link, tick cost (ksk-184d)

- [ ] **Closes:** ksk-184d (128 KiB boards at `s`, device static in
  `.bss`).
- **Equipment:** EBB36 CAN V1.2 with Katapult, CAN adapter as #157, 24 V,
  thermistor fitted, no motor needed; SWD under reset for the log
  (`--config-node 'firmware { status-pin "PB9" }'`).
- **Build:** `cargo build-fw btt-ebb36-v1.2 --board --config-node 'firmware { status-pin "PB9" }'`
  (and once with an `eddy-probe` `--config-node` on I2C.3/I2C.4 if an
  LDC1612 is fitted).
- **Do:** flash, boot, `$CLI --can can0 --id <ID> identify`, read the
  thermistor (`thermal` status), let it run 60 s idle with the host
  connected.
- **Expected:** boot log `... (STM32G0B1CB..., opt-level s) ...`; the
  device answers; temperature plausible; the 10 s tick-cost line stays
  below the period (400) with the host connected, at about the SKR's `s`
  numbers (thermal slot max about 205/276, host-loss action about 500).
- **Notes:** before this the EBB36 image was built at level 2. Not
  measured at any level: cost with motors streaming.

## 161. Panic log after the defmt switch (ksk-184d)

- [ ] **Closes:** ksk-184d (panic message through defmt).
- **Equipment:** as #151 (SKR Mini, debug probe), 12/24 V, no motor.
- **Build:** `cargo build-fw btt-skr-mini-e3-v3.0 --board --features panic-test`.
- **Do:** as the existing panic test: enable a driver and let the
  deliberate panic fire.
- **Expected:** outputs safe and LED on exactly as before; the log shows
  `panic at kiseki-fw-stm32/src/motion.rs:<line>: panic-test: deliberate
  panic with a motor busy` (location and message).

## 162. EBB36 128 KiB code shape: device in .bss, locked-out build (ksk-184d)

- [ ] **Closes:** ksk-184d (the `small_flash` shape: `DEVICE` holds a
  reference to a zero-initialised `StaticCell`; nothing else exercises it).
- **Equipment:** as #160; CAN adapter `can0`, `CLI` = `kiseki-cli` built
  with `--features socketcan`.
- **Build:** two images: (a) `cargo build-fw btt-ebb36-v1.2 --board
  --config-node 'firmware { status-pin "PB9" }'`; (b) the same with
  `--config-node 'firmware { status-pin "PB9"; watchdog #true }' --features boot-crystal-test`
  (the fake-failure build, as #157).
- **Do:** with (a): boot, `$CLI devices --can can0 --reset`, `$CLI --can
  can0 --id <ID> identify`, `$CLI --can can0 --id <ID> clock`, then 30 s
  idle and read the 10 s `motion tick cost` / `tick split` lines over SWD.
  Repeat identify and clock with (b), 10 s after power-up.
- **Expected:** (a) boots without a hard fault (the motion tick runs from
  the first SysTick with the device in .bss), identify answers with board
  `btt-ebb36-v1.2`, clock offset/rate settle, tick cost lines as #160.
  (b) log has `boot check failed: boot-crystal-test ...` and `BootCheck
  latched`, the board is reachable (identify answers) and locked out, no
  watchdog reset loop.

## 163. Bench image: tick cost with motors streaming, enables held off (bench-stream)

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
  $CLI --serial $DEV identify          # firmware ...-bench, SystemInfo bench: true
  $CLI --serial $DEV bench stream --profile a --seconds 30
  $CLI --serial $DEV bench stream --profile b --seconds 60
  $CLI --serial $DEV bench stream --profile c --seconds 30
  $CLI --serial $DEV bench stream --profile d --seconds 60
  ```
  (`--profile all` runs the four in a row; `b` and `d` first record
  `configs/printers/test-print.gcode` on a simulated `configs/printers/ender3-skr-mini.kdl`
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
$CLI --serial $DEV identify
$CLI --serial $DEV bench stream --profile a --seconds 30
$CLI --serial $DEV bench stream --profile d --seconds 60
$CLI --serial $DEV bench stream --profile b --seconds 60
$CLI --serial $DEV bench stream --profile c --seconds 30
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

## 164. Four motors over USB: no reply lost, profile b runs (ksk-t9n3)

- [ ] **Closes:** the transmit fix of ksk-t9n3 (`docs/protocol.md`
  "Transmit queue and reply matching").
- **Equipment:** SKR Mini E3 V3.0 (USB), the bench image of the fix
  (same safety precondition as #163).
- **Build / do:** the `bench-stream` ELF of the ksk-t9n3 handoff and the
  `kiseki-cli` of the same commit:
  ```sh
  $CLI --serial $DEV bench stream --profile a --seconds 30
  $CLI --serial $DEV bench stream --profile b --seconds 60
  $CLI --serial $DEV bench stream --profile c --seconds 30
  ```
- **Expected:** every profile ends `fault: none; final positions
  bit-exact`; `enqueue replies lost (host count): 0` in every report;
  `tx dropped` may be nonzero (topics only: thermal reports refused
  while the queue is near full) but profile b no longer fails. Before the
  fix: b failed within seconds with motor 0 `SequenceGap` 77/78.
  Results 2026-11-29 on `e52ca555` (raw logs kept outside the repo):
  a, b and d done. Profile b (four motors) runs 60 s bit-exact with 0
  replies lost, from SRAM (tick typical 176, max 730 device ticks; 1 338
  overrunning ticks of 1.17 M) and from flash (typical 214, max 868;
  3 463 overruns); one motor 99 (SRAM) vs 123 (flash). Worst entry
  lateness about 1 550 at the USB handle site (lock hold max about
  1 600; work before the lock max 7 225-8 321): contexts step 3's job
  (ksk-dhie), not this fix. **Profile c fails** at once on both images
  with `System/Late` (detail 4 236 SRAM / 6 172 flash, zero samples):
  the overrun monitor (cost over the period for several ticks in a row
  while moving), not a late start (diagnosis in bean ksk-t9n3: tick
  cost at 4 motors x 25 steps). Still owed: c, and a re-run of b on the
  fix round's image (session-bounded wait; minor fixes).
  Profile c on the burst build (ksk-afus, diagnosis 2026-11-30): rerun
  `bench stream --profile c` on the burst bench image together with a
  tick-profile run; expected `System/Late` again, because 4 motors x 25
  steps/tick is over the tick budget on the G0 (slot loop about 29 us of
  50 us plus evaluation; profile b alone already peaks at 730 of 400
  ticks), which is the #73 pass criterion failing, not a host or profile
  fault. The bench profile and host stream start are exercised bit-exact
  at 25 steps/tick on the simulator. Decision owed (user-visible): lower
  the burst `MAX_STEPS_PER_TICK` of the SKR until #73 passes.
  User decision 2026-11-30: set from the cost model now; after the delta
  review the limit was held at 25 (the model is unvalidated: decisions
  "Burst G0 limit: OPEN pending #73"). The profile c rerun at a lower count
  and the sweep are in #73 (`profile c --steps N`).


## 165. Normal image with the tick from SRAM (tick-in-ram default, ksk-t9n3)

- [ ] **Closes:** the `tick-in-ram` board option (DECIDED 2026-11-29;
  `fw/README.md` "Tick from SRAM") on hardware.
- **Equipment:** SKR Mini E3 V3.0 (USB, debug probe for the log); later
  the EBB36 (CAN) with its normal image.
- **Build:** `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main`
  (tick from SRAM by default; the config's image, which the config session
  below needs; `cargo build-fw btt-skr-mini-e3-v3.0 --board` is the same code
  and takes `--allow-firmware-mismatch` there); the fault path: `CARGO_TARGET_DIR=target-ramfail
  cargo build-fw btt-skr-mini-e3-v3.0 --board --features boot-ramtext-test`.
- **Do:** flash the normal image; boot log; `kiseki-cli --serial $DEV
  identify`; a short `--config configs/printers/ender3-skr-mini.kdl machine`
  session (home, a few moves) with the motors as usual. Then the
  `boot-ramtext-test` image: boot log, `identify`, `kiseki-cli fault`.
- **Expected:** normal image: boot log `tick-in-ram: 12924 bytes of tick
  code run from SRAM` (the count of this build), identify answers, the
  machine moves as with a flash image, no `TickOverrun`. Fault image: log
  `boot check failed: motion tick code in SRAM does not match its flash
  image`, `BootCheck` latched with detail cause 9, the board enumerates
  on USB and answers identify, LED shows the boot-check pattern, the
  motion interrupt never starts (no motion; `MotionStalled` may follow),
  the board does not reset by itself. Results 2026-11-29 on `e52ca555`:
  the normal SKR image (tick from SRAM) flashed, enumerates on USB,
  `identify` answers. Not yet: the boot log line, the `machine` session,
  the `boot-ramtext-test` image.


## 166. Transmit back-pressure and session end on hardware (ksk-t9n3 review round 4)

- [ ] **Closes:** the session-bounded wait for a transmit slot
  (`docs/protocol.md` "Transmit queue and reply matching") and the
  simulator's drain-rate assumption (`SimTx::FIRMWARE`, one datagram per
  motion tick, a model, not a measurement).
- **Equipment:** SKR Mini E3 V3.0 (USB, debug probe for the log); EBB36
  V1.2 over CAN (no CAN drain model exists).
- **Do:** (1) USB: start `bench stream --profile b`, then close the port
  without reading (kill the cli with SIGKILL while it streams) and
  reopen: `identify` answers with no stale reply, the log shows the new
  session at once and motion stopped (not after the host-loss timeout).
  Unplug mid-stream: same. (2) CAN: a four-motor stream on the EBB36 at
  its queue depth; `tx dropped` and replies lost in the report; then a
  host restart (node id forgotten and reassigned) mid-stream.
- **Expected:** no reply lost on either link; a closed or unplugged USB
  session stops motion within a tick of the session's end; no reply of
  the old session reaches the new one; CAN discovery and ASSIGN work
  while the queue is full. Results: (pending hardware run).

## 167. Motion tick without the lock (ksk-dhie step 3, firmware round 2)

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
  cargo build --release -p kiseki-cli        # matching kiseki-cli
  ```
- **Do:** (1) bench image: `identify` (`-bench`), then `bench stream
  --profile a|b|c|d` as in #163, and the 10 s log. (2) Compare with the
  last #163 run (step 2, tick from SRAM): entry lateness max and its
  site, lost ticks, overruns, tick/fast/chore max and typical, per-site
  holds. (3) During (1), a `kiseki/system/timing` read every second
  (the bench command does this): no lost tick from the read itself.
  (4) Normal image: identify, a short stream (`machine` or `gcode` on a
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

## 168. A refused motion tick latches InternalError (ksk-q35o)

- [ ] **Closes:** ksk-q35o on hardware (the refused-tick latch,
  `docs/firmware-contexts-proposal.md` section 13 "second user").
- **Equipment:** SKR Mini E3 V3.0 over USB; debug probe for the log
  (optional); meter on a driver EN. **No printer config, motor power (VM)
  off.**
- **Build:** `cargo build-fw btt-skr-mini-e3-v3.0 --board --features refused-tick-test`;
  flash as in #17.
- **Do:** before 5 s after boot: `$CLI --serial $DEV motor enable 0`
  (succeeds, EN active). Wait 10 s. Then `$CLI --serial $DEV identify`;
  `$CLI --serial $DEV motor enable 0`; `$CLI --serial $DEV clear-fault`;
  `$CLI --serial $DEV identify`; `$CLI --serial $DEV bootloader`; flash the
  default image back.
- **Expected:** about 5 s after boot the log shows `refused-tick-test:
  thread mode holds the motion state for three ticks`, then `motion tick
  refused its state (N refusals, a second user): InternalError latched
  ...` with N 2 or 3, and the 10 s log line `motion interrupt state
  refused N accesses`. EN goes inactive at that moment and stays so. LED:
  fast blink (latched fault). The first `identify` prints `fault reported:
  Fault { source: System, code: InternalError, severity: Shutdown, ... }`
  with detail 0x0001_0000 + N (65538 or 65539); `motor enable 0` fails naming `Faulted`;
  `clear-fault` clears nothing and the fault is shown again; the second
  `identify` answers; `bootloader` is accepted. No watchdog reset (the
  interrupt kept counting while refused).

## 169. Timed step output on the G0: event interrupt, fill cost, pins (ksk-3kkc round B; slot table superseded by #171)

- [ ] **Closes:** the round-A/B cost estimates of `docs/motion.md` "Timed
  step placement" (QEMU Cortex-M0 instruction counts, not cycles,
  `fw/step-time-bench/run.sh`): fill + seal about 250 instructions per
  moving motor and 40 per step (typical tick 1 230, over budget 4 x 10
  6 189); event handler 127-135 instructions per isolated event, about 85
  per event back to back; and the timed output on real pins (DIR setup,
  spacing, counts, late frames, stops), `fw/README.md` "Timed step output".
- **Equipment:** SKR Mini E3 V3.0 over USB, logic analyser (>= 24 MHz,
  3 channels + GND) on EXP1: pin 4 = PB8 (copy of X STEP), pin 5 = PB9
  (copy of Y STEP), pin 10 = PB5 (frame / tick marker), pin 2 = GND.
  **Motor power (VM) off** (bench images never enable a driver).
- **Build** (from `fw/`; each command overwrites
  `target/thumbv6m-none-eabi/release/kiseki-fw-stm32`, copy it away):
  1. timed bench: `cargo build-fw btt-skr-mini-e3-v3.0 --board --config-node 'firmware { step-output "timed" }' --set step-mirror=PB5,PB8,PB9 --features bench-stream`
  2. burst bench, same pins: `cargo build-fw btt-skr-mini-e3-v3.0 --board --set step-mirror=PB5,PB8,PB9 --features bench-stream`
  3. normal image (unchanged behaviour): `cargo build-fw btt-skr-mini-e3-v3.0 --board`
  4. host: `cargo build --release -p kiseki-cli` (repo root).
- **Do:** flash (1); check the boot log: `interrupt priorities read back
  (boot, ...): SysTick 1 (want 1), NVIC lines 0..31 min 0 max 2 (0 not at
  their level, step events line Some(15); ...)`, motion tick 10000 Hz
  (800 device ticks), no lock-out. Run `kiseki-cli --serial DEV bench
  stream --profile all` with the analyser capturing; save the report.
  Flash (2), run the same profiles and capture. Flash (3): identify, `bench
  stream` refused (not a bench image), a short normal move with a driver
  enabled if convenient (burst at 20 kHz as before).
- **Expected (estimates, not evidence):**
  * timed report lines: `timed steps: N events in F frames` with F = the
    profile's ticks at 10 kHz; steps lost 0, clamped 0, seal waits 0,
    frames not sealed in time 0 after the first, frames late 0.
  * event entry lateness: almost every entry in the `<= 1 us` bin
    (entry latency about 16 cycles plus the counter read); a tail into
    `<= 2`/`<= 4 us` from PRIMASK critical sections (USB, embassy); max
    below 16 us. Handler run max about 3-5 us for an isolated event
    (about 200 cycles: entry, 130 instructions from SRAM, the 375 ns
    high time, exit), longer when several events lie within 2 us of each
    other (looped) or a frame starts.
  * placement cost (fill + seal, ticks with steps): one motor at about
    1 step/tick about 450 instructions, 80-120 device ticks (10-15 us);
    four motors (profile b) 1 200-1 600 instructions, 250-350 device
    ticks; over-budget ticks (profile c at 25 steps/tick on 4 motors)
    several thousand device ticks: profile c is expected to overrun the
    10 kHz tick (`Late` / guard) on the timed image and is a measurement
    of the over-budget path, not a pass criterion.
  * profile b (four motors, print replay) at 10 kHz: evaluation plus
    placement plus the events that preempt the tick about 60-80 % of the
    800-tick period: marginal against the proposal's 70 % gate; no guard
    trip expected (7/8). If it trips, record the tick and fill numbers:
    that is the ksk-3380 work list.
  * analyser, timed: X/Y mirror edges spread through the tick (no bursts
    at the marker); at constant speed the intervals uniform to one slot
    (8 device ticks) plus the lateness; high time >= 375 ns, low >= 375
    ns; the marker toggles every 100 us. Burst: pulses in a burst right
    after each marker edge (every 50 us). Step counts per motor equal on
    both images for the same profile (`final positions bit-exact` in both
    reports).
  Record measured cycles per event, per motor and per step here and in
  `docs/motion.md`.

## 170. Timed step output, fix round B: advertised limit, entries, run cap, guard (ksk-3kkc; slot table superseded by #171)

- [ ] **Closes:** the fix round's estimates (`docs/decisions.md` rows
  "Timed G0 limit", "event interrupt runs", "overrun guard"): the event
  interrupt's cost model `step_play::G0_COST` (36 device ticks per entry
  with one pulse, 24 per further pulse), the advertised 4 steps/tick
  (40 k steps/s per motor), handler entries following events (an idle
  stream about one entry per 4 frames), the longest run, and the guard
  judging SysTick's own work.
- **Equipment:** as #169 (SKR Mini E3 V3.0 over USB, VM off; analyser
  only for the mirror images).
- **Build:** the four ELFs and the host of the fix round's handoff
  (`fw/target/steptime-b/`: `skr-bench-timed.elf` without mirror pins,
  `skr-bench-timed-mirror.elf`, `skr-bench-burst-mirror.elf`,
  `skr-normal.elf`).
- **Do:** flash `skr-bench-timed.elf`; boot log `max 4 steps/tick =
  40000 steps/s per motor`; `kiseki-cli --serial DEV bench stream
  --profile all`, save the report. Then the mirror images with the
  analyser as #169.
- **Expected (estimates):**
  * every profile, profile c (four motors at the new limit, reversing)
    included: steps lost 0, no `InternalError`, no guard trip, final
    positions bit-exact; profile c shows steps to the tail (budget) > 0.
  * handler entries (`runs` per window, kiseki-cli timing) about the
    events plus one kick per frame with work, not two per frame; idle
    ticks: about one entry per 4 frames.
  * handler run max <= about 5 us (40 device ticks) in profiles a, b and
    d; its path line names what the longest run did; <= about 10 us in c.
  * tick typical on a no-step tick within about 20 device ticks of the
    burst build's (no kick entry per tick any more).
  * "begun after their start": 0 or 1 (frame 0) per window.
  Record the per-entry and per-pulse cost (run max of an isolated event;
  run max / pulses of a capped run) and re-derive `G0_COST` /
  `G0_TIMED` from them.

## 171. Timed step output, interval mechanism (ksk-3kkc, user decision 2026-11-29) and segment staging (ksk-afus)

- [ ] **Closes:** the cost model `step_interval::G0_COST` (65 device
  ticks per step event with four motors active, 18 per further motor in
  the same write, fill 40 per sample, other 190), the advertised limits
  (SKR 1 step/tick, one motor 6), the timing rules on real pins, and the
  segment staging plus bounded catch-up (profile c no longer fails at
  once), `docs/motion.md` "Timed step output", `fw/README.md` "Timed step
  output".
- **Equipment:** SKR Mini E3 V3.0 over USB, VM off; logic analyser
  (>= 24 MHz) on EXP1 PB5/PB8/PB9 for the mirror images.
- **Build:** `fw/target/steptime-b/`: `skr-bench-timed.elf`,
  `skr-bench-timed-mirror.elf`, `skr-bench-burst-mirror.elf`,
  `skr-normal.elf`; host `cargo build --release -p kiseki-cli`.
- **Do:** flash `skr-bench-timed.elf`; boot log `max 1 steps/tick`;
  `kiseki-cli --serial DEV bench stream --profile all`, save the report;
  then `skr-bench-burst-mirror.elf` and `skr-bench-timed-mirror.elf` with
  the analyser (profile a, one motor at 1000 steps/s; profile b).
- **Expected (estimates):**
  * every profile: steps lost 0, no `InternalError`, no guard trip,
    positions bit-exact; profile c (segment starts on four motors in the
    same tick every 200 ticks) completes at the advertised rate on both
    outputs (staging: one pop per tick; catch-up at most 2 samples).
  * `event interrupt cost`: mean per entry <= run max + 6 (by
    construction); with four motors about 65 device ticks per entry
    (8 us), one motor about 57; record both and set `G0_COST.entry` and
    `.pulse` from them (and from `fill` the `G0_COST.fill`).
  * analyser, one motor at 1000 steps/s (profile a): interval median
    1000.0 us, std <= 1 us, extremes within about +-3 us (entry latency
    plus PRIMASK sections; the handler no longer passes frames); four
    motors (profile b): no overruns from segment starts; tick max below
    the 800-tick period.
  * PB5 toggles exactly every 100 us (one per motion tick entry) in both
    images; the timed image's handler entries no longer bunch with the
    marker.


## 172. Timed step output, review C round: one entry per step, path-independent step time (ksk-3kkc)

Images in `fw/target/steptime-b/` (commands in the bean's round-C summary):
`skr-bench-timed.elf` (full statistics), `skr-bench-timed-lean.elf`
(busy/entries/steps only: the true handler cost),
`skr-bench-timed-mirror.elf`, `skr-bench-burst-mirror.elf`, `skr-normal.elf`.

1. Lean image, profile a (one motor, 1000 steps/s) and the four-motor print
   mix: `handler entries` equal to `steps` (one per step, was 2); busy per
   step (expected 70-90 device ticks); set `G0_COST.entry` from it.
2. Full image, same profiles: step lateness histogram. Expected nearly all
   steps <= 0.25 us; a tail up to the longest PRIMASK section. If steps
   sit at a fixed lateness above 0.25 us, raise `PlayTiming::lead` /
   `lead_kick` by that much.
3. Mirror image on the analyser, profile a: STEP intervals within +-125-250
   ns of 1000 us except where a critical section delayed an entry (the
   +-4.5 us cluster of round C gone).
4. Profile c (four motors starting and reversing together at the limit):
   completes without `Late`; the overrun monitor now judges the tick's own
   cost (wall less TIM2 busy).
5. Profile b on burst and timed: same steps in the same time (bench
   recording at the device's tick rate is still OPEN, see the handoff).

**Results 2026-11-30 (SKR, no motor driven):**

- [x] 1. Lean timed image, one motor: 30 422 steps in 30 422 handler
  entries (one per step); handler 78.7 device ticks per step (about 630
  cycles); tick typical 157 of 800; 0 overruns. `G0_COST.entry` set to 79
  (landing round). Four-motor print mix: 0 overruns, tick max 641,
  bit-exact.
- [x] 4. Limit profile (4 motors x 1 step/tick): completes bit-exact; tick
  typical 677 of 800, 761 overrunning ticks (monitor counts, no fault);
  handler 50 device ticks per step (coincident steps share entries).
- [x] 3. Analyser, mirror image, one motor at 1000 steps/s: 80 % of
  intervals within 0.25 us, 88 % within 1 us; clusters at +-2.7, +-3.3,
  +-4.3 us, extremes +-4.4 us. The clusters match interrupt-masked
  sections longer than the 1 us lead (Embassy's time queue and USB; our
  outbox copy): open (landing review finding 4), recorded as known jitter
  of the experimental option.
- [!] The mirror bench image tripped the overrun guard (window rule) on
  the limit profile: expected at the advertised limit (about 3 % margin
  on the 7/8 window; the mirror writes add to it). The model's tick at the
  limit (666) is asserted within the window budget at compile time; the
  measured one is not. Not a hazard (tripping is the safe direction).
- [ ] 2, 5 and the catch-up counter (timing page 2 `catch_up`, `kiseki-cli
  bench stream`): not yet run. Expected `catch_up` 0 on every profile.

## 173. Timed step output at 5 kHz with the hand-shaped handler (ksk-3380, ksk-3kkc)

Equipment: SKR Mini E3 V3.0 on USB, logic analyser on EXP1 (pins 4, 5,
10, GND), no driven motors. Images in `fw/target/handshape/` (build
commands in `docs/motion.md` / `fw/README.md`; the handoff lists them).
Baseline: #172 and the coordinator's 2026-11-30 table at 10 kHz (lean:
a 79.0/step, c 49.0/step, tick median 657, TickOverrun on c).

- [ ] `skr-bench-timed-lean.elf`, `kiseki-cli --serial DEV bench stream
  --profile all`: `motion_tick_ticks` 1600; handler busy per step on
  profile a (expected about 45-50 device ticks, was 79; `G0_COST.entry`
  was estimated at 50; measured 70, see the results below), per entry on c; tick median
  and the overrun count on c at the new limit (2 steps/tick, 10 000
  steps/s per motor): no TickOverrun; fill median per tick; profile b now
  replays the print at the recorded speed (recording at the device's tick
  rate).
- [ ] `skr-bench-timed.elf` (full statistics): the lateness histogram. The
  late-step statistics now run after the falling edge (before: between
  the set write and the reset, which widened the pulse and is what the
  full image's 3.1 us pulse was); expected: most steps within 1-2 us; if
  they are still late by a fixed amount, the 1 us `lead` is shorter than
  the path from the compare to the spin (about 14 device ticks estimated
  for the shaped handler, about 25 before): calibrate `PlayTiming::lead`.
- [ ] `skr-bench-timed-lean-mirror.elf` (lean statistics, mirrors
  PB5/PB8/PB9) on the analyser: STEP pulse width (expected 0.4-2.5 us:
  the motor's advance, and on an entry's last step the next entry's take,
  run during the high time) and interval uniformity on profile a (1000
  us apart, jitter only from interrupt-masked sections). Compare with
  `skr-bench-timed-mirror.elf` (full statistics): same pulse width now.
- [ ] `skr-normal.elf` (burst): unchanged, 20 kHz.
**Results 2026-11-30 (SKR, bench images, drivers held off, no motor driven;
ran on the handshape branch 3c0428e9):**

- [x] Lean timed image (`skr-bench-timed-lean.elf`), 20 s per profile,
  period 1600 device ticks, 0 overruns, bit-exact on every profile:

  | profile | tick min/med/typ-max (max) | handler per entry / per step | fill median (max) |
  |---|---|---|---|
  | a | 149/154/159 (406) | 69.9 / 69.9 | 48 (69) |
  | b | 225/292/349 (782) | 58.0 / 57.4 | 48 (205) |
  | c (4 motors x 2 steps/tick) | 538/543/595 (1233) | 112.8 / 28.2 | 168 (168) |
  | d | 140/146/153 (469) | 67.9 / 67.9 | 48 (107) |

  `G0_COST.entry` set to 70 (isolated step; the estimate of 50 was wrong
  and is replaced); advertised limits now SKR 2 steps/tick = 10 000 steps/s
  per motor, one motor 11. The 200-cycle handler target is not met
  (about 560 cycles isolated; 226 cycles per step when four share an entry).
  Profile b now replays at the same step rate on both devices.
- [x] Analyser (24 MHz, 3 s windows), mirror images:

  | image | profile | within 0.25 us / 1 us of median | extremes us | abs change of interval med / p90 / p99 us | pulse ns min/med/max |
  |---|---|---|---|---|---|
  | timed lean | a | 88.3 % / 90.6 % | -4.42 / +4.46 | 0.04 / 1.54 / 4.71 | 1333/1333/1375 |
  | timed full | a | 75.6 % / 76.1 % | -4.54 / +4.50 | 0.04 / 3.92 / 5.88 | 1417/1458/1458 |
  | burst | a | 89.6 % / 90.3 % | -7.08 / +7.08 | 0.04 / 2.33 / 6.92 | 417/500/542 |
  | timed lean | b m0 | - | - | 3.62 / 11.54 / 109 | 1250/2708/6208 |
  | timed lean | b m1 | - | - | 4.04 / 11.67 / 83 | 1292/2708/6208 |
  | timed full | b m0 | - | - | 2.46 / 10.21 / 107 | 1208/3708/6208 |
  | burst | b m0 | - | - | 45.50 / 52.29 / 98 | 417/500/542 |
  | burst | b m1 | - | - | 45.92 / 52.42 / 100 | 417/500/542 |

- [!] **Open finding.** On a single constant-rate motor (profile a) about
  10 % of step intervals deviate by more than 1 us from the median (up to
  +-4.5 us) in both timed and burst builds (burst +-7 us). Attributed, not
  yet proven, to interrupt-masked sections (Embassy's time queue, the USB
  driver, our own PRIMASK sections such as the fill's `arm_idle`). The
  1 us lead is not the cause (it explains about 0.75 us at most). In the
  four-motor print mix the timed build's interval-to-interval change is
  3.6 us median / 11.5 us p90 against 45.5 / 52.3 us for burst, so the
  timed output is clearly better there. The timed pulse is 1.3-1.5 us
  (needs the motors' STEP minimum, 100 ns on the TMC2209: met).
- [ ] Still owed: `lead` / `lead_kick` calibration (per chip, from the
  compare-to-spin latency plus margin; the full image's lateness histogram
  was not read for this), the masked-section measurement and bounding,
  driven-motor tests, `skr-normal.elf` unchanged check, the EBB36 and H723.

## 174. Hardware fan PWM: frequency, duty, changes, forced-safe level (ksk-l3nj)

Equipment: SKR Mini E3 V3.0 on USB, logic analyser on EXP1 PB9 (D1) and
PB8 (D0) (and GND), no fan, heater or motor switched. Images in
`fw/target/hwpwm/` (build commands in `fw/README.md` "Bench test fans"):
`skr-testfans-100hz.elf` (`--set test-fans=PB9:TIM17_CH1,PB8`: fan 0 =
PB9 on TIM17_CH1 at 100 Hz, fan 1 = PB8 on software PWM),
`skr-testfans-25khz.elf` (`...PB9:TIM17_CH1:25000,PB8`),
`skr-testfans-tim4.elf` (`PB9:TIM4_CH4,PB8:TIM4_CH3`, both hardware on the
general-purpose TIM4; since ksk-8syf TIM4 is the time driver and the build
refuses it: use `PB5:TIM3_CH2` or a TIM17 pin instead), `skr-testfans-slowtick.elf` (100 Hz image plus
`--features slow-tick-test`), and the normal `skr.elf` (FAN2 PB15 on
TIM15_CH2: boot log only, its output is not probed). The board's own fans
(PC6, PC7, PB15) stay held inactive in every test-fan image. Expected
values: `docs/thermal.md` "Fan PWM".

Ran 2026-11-30 on the SKR (test fans on the spare pins PB9 hardware / PB8
software, analyser at 24 MHz, no real fan, heater or motor switched);
results below. OPEN until fixed and re-measured: the boot pulse.

- [ ] Boot log (RTT) of each image: `fan PWM per fan` line (`[Some((17, 1,
  2, 100)), None]`, counts `[64000, 0]`; 25 kHz: `2560`), `fan PWM on
  TIM17: 100000 mHz from a 64000000 Hz timer clock (prescaler 9, 64000
  counts per period)`. Normal `skr.elf`: `[None, None, Some((15, 2, 5,
  100))]`.
- [!] Before any command: PB9 and PB8 low (inactive), no glitch at boot
  (capture from reset). **Failed, OPEN.** `skr-testfans-100hz.elf`: on
  every `probe-rs reset` PB8 and PB9 rise in the same sample and stay high
  534-536 ms, then fall in the same sample (1.19592 -> 1.73161 s,
  1.19158 -> 1.72604 s; slowtick image from a tripped state 1.19033 ->
  1.72475 s); PB5 (not driven) stays low. First boot right after
  `probe-rs download`: one 0.5 ms high pulse on both instead. `skr.elf`
  (PB8/PB9 never driven): low through a reset. Code analysis (fix round,
  `fw/README.md` "Boot-stage marker"): the firmware's first statement
  drives both low (`SAFE_LEVELS` holds them low, `main.rs`
  `safe_outputs_early`); nothing in the image drives them high; the ~535 ms
  matches Katapult's double-reset wait (`docs/katapult-interface.md`),
  during which every pin, heaters and fans included, is in its reset state
  (hi-Z). Re-measure with the boot-marker image and a pull-down (#174b
  below) to decide driven vs hi-Z.
- [x] `CLI=target/release/kiseki-cli; DEV=/dev/ttyACM0`; for each duty D
  in `0 1/255 10% 50% 99% 100%`: `$CLI --serial $DEV fan 0 D` and
  `$CLI --serial $DEV fan 1 D`; measure on PB9 (hardware) and PB8
  (software): frequency (expected 100.000 Hz hardware; software 100 Hz
  with edges on the 200 us thermal grid), high time per period (hardware
  expected 0, 39.2 us, 1.000 ms, 5.000 ms, 9.900 ms, constant high; 1/255
  is 251 of 64 000 counts), and the spread over 100 periods (hardware:
  none beyond the analyser's sample; software: 200 us steps, exact on
  average). **Result:** hardware 100 Hz measured 99.997 Hz, period jitter
  0.04 us; high time 0 / 39.21 us (1/255) / 1000.04 us (10 %) /
  5000.17 us (50 %) / 9900.29 us (99 %) / constant high (100 %).
  Software (PB8) for comparison: 10 % and 50 % at 100 Hz with a high-time
  spread of about +-3 us; 1/255 as a 200 us pulse every fifth period
  (20 Hz); 99 % as a 19.8 ms pulse at 50 Hz.
- [x] 25 kHz image: frequency 25.000 kHz, the same duties (1/255 -> 10
  counts, 0.16 us; this line said 0.39 us before, a slip). **Result:** 25000.000 Hz; 10 % = 4.00 us, 50 % =
  20.00 us, 99 % = 39.58 us; 1/255 = 0.12-0.17 us (one analyser sample at
  24 MHz: matches the 0.16 us expected).
- [x] Glitch-free change: with the analyser running, `fan 0 10%` then
  `fan 0 90%` then `fan 0 10%` repeatedly; every period is either the old
  or the new duty (no runt or double pulse at the change). **Result:**
  10 -> 90 -> 30 % on PB9: only pulses of exactly the three widths,
  constant period. The software pin showed one cut period (2.4 ms) at a
  duty change (expected for software PWM).
- [x] Session end: `fan 0 50%` and `fan 1 50%`, let the CLI exit; both
  keep running (unchanged behaviour: session end and host loss turn
  heaters off, not fans). After the host-loss timeout (if set): still
  running. **Result:** both keep running at the commanded duty.
- [x] Forced safe after a fault: `skr-testfans-slowtick.elf`; within 5 s
  of boot `$CLI --serial $DEV fan 0 50%; $CLI --serial $DEV fan 1 50%`,
  then at 5 s the overrun guard trips (`TickOverrun`): PB9 and PB8 go low
  within a few ms and stay low (hardware: compare 0 and update event from
  `force_safe_levels`, re-forced every tick). **Result:** both pins low
  within the same 2.4 ms and stay low.
- [ ] Bootloader entry (Katapult installed): `fan 0 50%`, then
  `$CLI --serial $DEV bootloader`: PB9 low before the reset (then the pin
  is in its reset state under Katapult).
- [ ] General-purpose-timer image (`PB5:TIM3_CH2` plus a second pin; TIM4 is refused since ksk-8syf): the same duty table (hardware).
- [ ] Not yet run: boot log lines, bootloader entry, general-purpose-timer image. Since the
  fix round the terminal paths (panic, HardFault, bootloader entry) also
  return each hardware-PWM fan pin to a plain GPIO output
  (`hal::force_safe_terminal`): in the bootloader-entry check, PB9 is low
  before the reset as before.
- [ ] Note for the observer: the fan timers are not frozen under a halted
  debugger, so a hardware-PWM fan keeps its duty while the core is halted
  (a software-PWM fan stops at its last level).

### 174b. Boot pulse: driven or hi-Z, and when (fix round, OPEN)

Equipment as #174, plus a fourth analyser channel on EXP1 pin 7 (NRST) if
possible, and a 10 kOhm resistor. Image
`fw/target/hwpwm/skr-testfans-marker.elf`
(`--set test-fans=PB9:TIM17_CH1,PB8 --set boot-marker=PB5`): PB5 rises
at the firmware's first statement, falls once `safe_outputs_early` has
driven every power output and test fan inactive, rises after
`embassy_stm32::init`, falls after the power outputs are held, rises after
the fan timers are set up and stays high.

- [ ] Capture PB8 (D0), PB9 (D1), PB5 (D2), NRST (D3) from 1 s before
  `probe-rs reset` to 3 s after; three resets with at least 1 s between.
  Expected if the high level is pre-firmware: PB8/PB9 fall within a few us
  after PB5's first rise (between its first rise and first fall), and PB5's
  first rise is ~0.5 s after NRST rises (Katapult's wait).
- [ ] The same with 10 kOhm from PB8 to GND (PB9 left as is): if PB8's
  high phase disappears and PB9's remains, the high level was a hi-Z pin
  read by the analyser, not a driven output; if both remain, something
  drives the pins before the firmware runs (Katapult build options: its
  "GPIO pins to set at startup").
- [ ] The same capture with `skr.elf` and the marker image's PB5 as the
  only reference, to repeat the "no high phase" observation.
- [ ] Identify on the test-fan images now reports a build hash different
  from `skr.elf`'s and from each other's (`--set test-fans` enters it).

## 175. G0 time driver on TIM4; SKR FAN0/FAN1 hardware PWM on TIM3 (ksk-8syf, OPEN)

**Image:** the config's image, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** second item: no analyser on PC6/PC7/PB15; watched by ear: FAN0 (heat-break fan) and FAN2 (part cooling) spin at 50 %, 100 %, 25 % (audible speed difference) and stop at 0 %; the other fan stays still. Both warble audibly at 50 % and 25 % (100 Hz PWM, bean ksk-vr0m). FAN1 not connected. Boot log (first item): `fan PWM on TIM3: 100000 mHz ...` and `fan PWM on TIM15: ...` lines present. Frequency not measured.

Embassy's time driver moved from TIM3 to TIM4 on the G0B1 (chip feature
`time-driver-tim4`; the vector is the shared `TIM3_TIM4`). The SKR board
file now has FAN0 `pwm="TIM3_CH1"` (PC6, AF1), FAN1 `pwm="TIM3_CH2"` (PC7,
AF1), 100 Hz (one frequency, one timer). The SKR board hash changed, so
every image must be rebuilt. The first item ran in part on 2026-11-30; no PWM has been measured on PC6/PC7.

- [ ] Time driver on TIM4 (normal image, no test fans): the board
  enumerates over USB, `kiseki-cli --serial $DEV identify` answers, clock
  exchange converges (`clock` shows offset and drift settling), the
  supervisor/status task keeps running (LED 1 Hz, no watchdog or
  `StatusStalled` reset over 5 minutes: Embassy's timers wake). Log shows
  one `fan PWM on TIM3: ...` and one `fan PWM on TIM15: ...` line.
  Expected: as before the move; any hang or missing wake-up means the
  time driver or its interrupt (`TIM3_TIM4`, level 2) is wrong.
  - **Result 2026-11-30 (SKR, normal image, nothing energised):** the
    board enumerates, `identify` answers, `clock` and `clock --seconds 5`
    converge (7999999.6 Hz, -0.05 ppm, max residual 228 device ticks).
    Registers read over the probe: TIM4 running with its interrupts on
    (CR1 0x01, DIER 0x07); TIM3 CR1 0x81, DIER 0, PSC 9, ARR 63999
    (100 Hz), CCR1 = CCR2 = 0, CCER 0x11; PC6/PC7 in alternate function
    AF1 and reading low. Not done: the 5 minute run, the LED and the
    log lines.
- [ ] PWM on the real fan pins (OPEN, needs a fan or an analyser lead on
  PC6 and PC7 (FAN0/FAN1 header or the MOSFET gate), 3.3 V logic):
  `kiseki-cli --serial $DEV fan 0 50%` and `fan 1 25%`, then 0 % and 100 %.
  Expected: 100 Hz square wave on PC6 at 50 % and on PC7 at 25 % (high =
  on, `active-low=#false`), 0 % and 100 % constant; changing one fan's
  duty does not disturb the other; a fan on FAN0/FAN1 spins accordingly.
  Record the measured frequency (expected 100 Hz within the HSE tolerance).

## 176. Input shaping and pressure advance: first motion on a real printer (ksk-flk6, OPEN)

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

Nothing of ksk-flk6 has run on hardware. Needs a printer that already
prints unshaped (motors, homing, heaters verified by the earlier entries).
Equipment: the printer, filament, a ruler or calipers. Config: add
`input-shaper "mzv" frequency=40` to axes X and Y and
`pressure-advance 0.04` to `extruder`.

- [ ] Dry run without filament (`allow-cold-extrusion #true`, filament
  unloaded): `kiseki-cli --config configs/printers/<x>.kdl print configs/printers/test-print.gcode`.
  Expected: the job completes, no fault, the end-of-job report shows every
  device's least queued motion at or above the 100 ms guarantee, the motors
  end on their targets (`machine position` equals the last G-code
  position). Record the least queued motion per device and the job time
  with and without the two settings (simulator: 7:23 vs 7:15 cartesian,
  7:08 vs 7:00 CoreXY, with `mzv` 40/35 Hz and advance 0.04 s).
- [ ] The same on the CAN toolhead printer (E advanced over CAN): record
  the toolhead's least queued motion and any "below the guarantee"
  warning. Expected none (simulated bus: 150 ms least queued). If it
  falls below, record the print section; the remedy is the cubic refit
  (bean ksk-g79n).
- [ ] Pause and cancel during the print (`kiseki-cli` job keys): the
  toolhead stops without a jerk, resume continues on the path.
- [ ] Limits on a real extruder (simulator: proven bounds and wire tests,
  `crates/kiseki-machine/tests/shaping_limits.rs`): during the print no
  skipped extruder steps at retractions right after a printing move and
  at the ends of accelerations. Record the config's extruder limits with
  the result.
- [ ] CoreXY only, different shapers on X and Y (`mzv` 40 Hz on X, `zv`
  55 Hz on Y), `max-velocity` raised to the value bring-up still accepts
  (just below the belt step limit it reports): a file of fast shallow
  zig-zags about a diagonal and fast X/Y-aligned travels. Expected: no
  fault ("segment generation: ... exceeds the limit" must never appear);
  X/Y-aligned travels run at about half the belt step limit, diagonals at
  full speed. Do this only where that speed is mechanically safe.
- [ ] `SET_INPUT_SHAPER`, `SET_PRESSURE_ADVANCE` and `M900 K0.05` from a
  G-code file between moves: the toolhead stops for each command that
  changes a value and does not stop for one that repeats the value in
  force; the report line prints the new values.

## 177. Input shaping: ringing test print (ksk-flk6, OPEN)

Equipment: the printer, filament, calipers. No measurement tool exists
(bean ksk-2xzs), so the frequency is read off a print.

- [ ] Print a thin-walled square tower (one perimeter, 100 mm/s outer
  wall, acceleration 3000 mm/s^2 or the printer's limit, square corner
  velocity 5) with no shaper. Measure the ripple spacing `d` after a
  corner on the X faces and the Y faces: `f = v / d` (speed over spacing).
  Record both frequencies.
- [ ] Set `input-shaper "mzv" frequency=<f>` per axis and print again.
  Expected: the ripple after corners is gone or clearly weaker on both
  faces; corners are slightly rounder. Record photographs side by side.
- [ ] Repeat with `zv` and `zvd` at the same frequencies; record which
  leaves the least ripple and the corner rounding of each.
- [ ] Set the shaper 20 % off frequency: expected visible ripple again
  with `zv`, less with `zvd` (simulator figures at 10 % error: 15.6 %,
  8.5 % and 2.4 % residual for zv, mzv, zvd).

## 178. Pressure advance: calibration print (ksk-flk6, OPEN)

Equipment: the printer, filament. No tuning pattern generator exists
(bean ksk-3f6m).

- [ ] Print a 100 mm line set at alternating 20 and 100 mm/s (20 mm
  slow, 60 mm fast, 20 mm slow), one line per value, with
  `SET_PRESSURE_ADVANCE ADVANCE=<v>` before each line: 0 to 0.1 in steps
  of 0.01 for a direct drive, 0 to 1 in steps of 0.1 for a bowden tube.
  Expected: at 0 the line is thin after speeding up and fat after slowing
  down; one value gives an even line. Record that value.
- [ ] Print a 20 mm cube with sharp corners with that value: corners are
  neither bulged nor thin. Record against a cube printed with advance 0.
- [ ] Listen for the extruder skipping at the ends of accelerations with
  the chosen value; if it does, the move limits are too high for the
  extruder (`max-velocity`, `max-accel` in `extruder`): record them.
- [ ] Retractions: no extra stringing or gaps compared with advance 0
  (retractions are not advanced). Retractions run below
  `max-extrude-only-velocity` while advance is on (Ender example at 0.05:
  35.2 of 40 mm/s); if stringing gets worse, record it and the limit.

## 179. Fan tied to motor enable (ksk-lb6k)

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

Host-side rule; nothing new in the firmware. Needs a board with drivers
powered (motors may stay unplugged if the drivers tolerate it; otherwise
motors connected and free to hold), a fan or a meter on the fan output,
and a printer config with

```kdl
fan "controller" output="main:FAN2" { with-motors { off-delay 10; } }
```

- [ ] `kiseki-cli --config configs/printers/<x>.kdl machine` then `enable`: the
  fan output goes to 100 % within about 0.5 s of the enable (meter:
  supply voltage across the fan header; analyser: the PWM pin constant
  active).
- [ ] `disable`: the fan stays on for 10 s (+0.25 s), then stops.
- [ ] `enable`, then kill the host process (SIGKILL): the drivers release
  after the host-loss timeout (default 5 s); the fan stays on (stated
  behaviour: last duty kept). Reset the board: fan off.
- [ ] `enable`, SIGKILL the host and start `machine` again within the
  host-loss timeout (set `host-loss-timeout 30` for this step): the fan is
  on from the connect (the drivers still hold), not switched off; once
  bring-up has released the drivers it runs `off-delay` more and stops.
- [ ] `enable`, `home`, a few jogs: the fan stays on throughout; `fan
  controller 0.5` is refused ("set by its `with-motors` rule").

## 180. Temperature sensor and cooling fan (ksk-k4bt)

**Image:** the config's image of the config that is run (for the Trident config: one per device as in #132; for the Ender, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` or an edited copy built the same way).

Host-side law on existing device mechanisms (thermal reports, `fan/set`,
`FanLink`). Needs a board with a spare thermistor input and fan output
(SKR Mini E3 V3.0: none spare with a hotend and bed configured; use the
Octopus T2 + FAN1 of `configs/printers/trident-octopus-ebb36.kdl`, or a config
without a bed heater and its `THB` + `FAN2`), a 100 k NTC that can be
warmed by hand or a hot-air source, a fan or a meter/analyser on the fan
output.

- [ ] `kiseki-cli --config configs/printers/<x>.kdl machine`, `temps`/status: the
  sensor reads room temperature within 2 °C of a reference thermometer;
  fan off.
- [ ] Warm the thermistor slowly through 35 °C: the fan starts at about
  30 % (analyser: 30 % duty at 100 Hz or the board's `pwm-hz`); at 40 °C
  about 65 %; at 45 °C and above 100 %. Hold it above 45 °C for five
  minutes: no fault, fan at 100 %.
- [ ] Above 50 °C (`target + 5`): status shows the fan `forced` (device
  backstop). Kill the host process while above 50 °C: the fan stays at
  full; let the thermistor cool below 50 °C: the fan returns to the last
  duty the host sent (stated behaviour).
- [ ] With `max-duty 0.5` and a smaller `target` (e.g. 40, `min-temp` 30)
  and heat the thermistor past `target + 5`: the fan stays at 50 % (no
  `forced`, no hunting between 50 % and 100 %), the cap is honoured and
  the temperature simply rises; kill the host: the fan keeps 50 % (no
  device backstop for a capped fan, bean ksk-8e93).
- [ ] With the sensor on another board than the fan (Trident: `cool
  "hotend"` on a main-board fan): at start no warning and no burst at full
  speed within the first 2 s; unplug the toolhead board's CAN: within
  about 1.5 s the fan runs at full with a warning.
- [ ] Let it cool: the fan stays at 30 % down to 33 °C, then stops, and
  does not restart until 35 °C.
- [ ] Unplug the thermistor: within 0.5 s the fan runs at full and a
  warning `temperature-sensor ... reads below min-temp` appears; the
  machine does not fault. Plug it back: `reading again`, fan back to the
  law. Short the input: same with `reads above max-temp`.
- [ ] With `max-temp 60` in the `cool` block: warm past 60 °C: machine
  fault within about 1.5 s naming the fan and `max-temp 60`.

## 181. LED on a switched output (ksk-qlgv part 1)

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

Host-side role on a fan output; nothing new in the firmware. Needs an LED
strip (or a meter/analyser) on a free fan output and

```kdl
led "case" output="main:FAN2" { default 0.25; }
```

- [ ] Reset the board with the host not running: the LED is off.
- [ ] `kiseki-cli --config configs/printers/<x>.kdl machine`: after bring-up the
  LED is at 25 % (analyser: 25 % duty at the output's PWM frequency;
  SKR FAN2 is hardware PWM on TIM15_CH2, 100 Hz unless `pwm-hz` says
  otherwise). Visible flicker at 100 Hz: note it, and try `pwm-hz=1000`
  in the board file.
- [ ] `led case 1`, `led case 0`, G-code `SET_LED BRIGHTNESS=0.5`: the
  output follows (100 %, off, 50 %).
- [ ] With the LED on: raise a machine fault (unplug the hotend
  thermistor of a configured, powered heater, or press Ctrl-C during a
  `move` which halts and keeps the drivers), then kill the host: the LED
  stays on in both; `led case 0` after the thermistor fault still works
  while the host is alive; reset the board: off.
- [ ] A config with `led` on `main:FAN4` (Octopus) or `max-power 0` is
  refused by `kiseki-cli --config ... config` with a message.

## 182. Neopixel waveform on the analyser (ksk-qlgv part 2)

Bench chain on a free SKR EXP1 pin (no strip needed): the build moves
the LED data line to PB9 (TIM17_CH1, DMA1 channel 3 on `TIM17_UP`); the
board's Neopixel1 pin (PA8) rests low. Analyser on PB9 (and GND),
sample rate at least 24 MHz.

```sh
cargo build-fw btt-skr-mini-e3-v3.0 --board --set test-neopixel=PB9:TIM17_CH1   # flash as fw/README.md "Flashing"
kiseki-cli --serial /dev/serial/by-id/<skr> led info                 # LedInfo { chains: 1, max_bytes: 256, .. }
kiseki-cli --serial /dev/serial/by-id/<skr> led ff0000 00ff00 0000ff # one 3-LED frame (9 bytes)
kiseki-cli --serial /dev/serial/by-id/<skr> led 00ff00 --repeat 50 --every 5
```

- [ ] Boot log: `neopixel on TIM17: 80 counts per bit at 64000000 Hz (0: 22, 1: 45 counts high), up to 256 bytes per frame`.
- [ ] Idle: PB9 low from reset on (no pulse at boot beyond the documented boot-pulse caveat, #174b).
- [ ] The 3-LED frame: 72 bits, then low. Bit period 1.25 µs (inside 0.65..1.85 µs), T0H 0.344 µs (WS2812B 0.25..0.55, SK6812 0.15..0.45), T1H 0.703 µs (0.65..0.95 / 0.45..0.75), no gap or stretched bit anywhere in the frame (DMA keeps up). Decoded bytes (MSB first): `ff 00 00 00 ff 00 00 00 ff`.
- [ ] The repeated frames: every frame whole (24 bits), low time between frames at least 500 µs (datasheet reset: WS2812B above 50 µs, SK6812 80 µs); `led` reports `refused 0`.
- [ ] Edges: rise/fall well under 50 ns at the pin (OSPEEDR high).
- [ ] Reset into the bootloader (`kiseki-cli ... bootloader`) during a `--repeat` run: PB9 ends low.

## 183. Motion tick with continuous neopixel frames (ksk-qlgv part 2)

DMA bus contention bound: a tick overlapping a frame should run at most
about 10 % longer (`docs/thermal.md` "Addressable LEDs"). Bench image
with the test chain, drivers held off as for #163:

```sh
CARGO_TARGET_DIR=target-bench cargo build-fw btt-skr-mini-e3-v3.0 --board --set test-neopixel=PB9:TIM17_CH1 --features bench-stream
kiseki-cli --serial /dev/serial/by-id/<skr> bench stream --profile all --seconds 20
kiseki-cli --serial /dev/serial/by-id/<skr> bench stream --profile all --seconds 20 --leds 5
```

- [ ] Both runs complete; record the tick statistics (mean, max, overruns) of each profile with and without `--leds 5` (a whole 256-byte frame, 2.56 ms on the wire, every 5 ms: the line is busy about half the time).
- [ ] Max tick time with LEDs within about 10 % of the run without; no overrun that the run without has not.
- [ ] Analyser on PB9 during the `--leds` run: frames whole, gaps at least 500 µs.

## 184. Neopixel strip on the board header (ksk-qlgv part 2; needs the user)

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

A real WS2812B or SK6812 strip (a few LEDs) on the SKR's Neopixel1
header (PA8 through the 74LVC1G125 level shifter), header power by
jumper "Neo-PWR1" on 5 V. Default image (`cargo build-fw btt-skr-mini-e3-v3.0 --board`).
Config: the `neopixel "strip"` node of
`configs/printers/ender3-skr-mini.kdl` with `count` set to the strip.

- [ ] Bring-up (`kiseki-cli --config configs/printers/ender3-skr-mini.kdl machine`): the strip shows the `default` colour.
- [ ] `neopixel strip 1 0 0`, `neopixel strip 0 1 0 @2`, `neopixel strip 0 0 1 @1-3`, G-code `SET_LED RANGE=1-2 GREEN=1`: the right LEDs in the right colours (wrong colours: `color-order`).
- [ ] `max-brightness 0.25`: visibly dimmer; current at full white about a quarter of the uncapped value (meter in the 5 V line).
- [ ] An SK6812RGBW strip with `color-order "GRBW"`: `WHITE=1` lights the white LED only.
- [ ] Machine fault and host kill: the strip keeps its colours; board reset: the strip keeps what it had latched or goes dark (LED-dependent), the data line is low.

## 185. Cubic segments and the queued-time guarantee on hardware (ksk-s9ay)

The segment fit (corner tolerance tied to the merge tolerance, cubic fit
of dense stretches; `docs/motion.md` "Cubic fit of dense stretches") has
run on the simulator only. The firmware has always accepted order-3
segments (the evaluator's `d3`), but no print stream with cubic segments
has played on a board. Default image on the SKR Mini E3 V3.0, drivers off.

- [ ] `kiseki-cli --serial PATH bench stream --profile b` (recorded print
  segments of `configs/printers/test-print.gcode`, now about 14 % cubic on the
  Ender example): expected no fault, the final position check bit-exact,
  motion tick cost within the burst image's budget (`fw/README.md`); record
  the tick cost next to the last measurement without cubic segments.
- [ ] The same with `--config-node 'firmware { step-output "timed" }'` (bench image): expected no
  `INTERNAL_STEPS_LOST`, no late steps beyond the earlier runs.
- [ ] With a printer printing (after #176): `print configs/printers/test-print.gcode`
  reports every device's least queued motion at or above 100 ms; record
  it and the segment count per device with `--sim` for comparison.

## 186. G0 burst at 10 kHz: limit, sweep, idle tick (ksk-afus; user decision 2026-11-30)

- [ ] **Closes:** the PROPOSED G0 burst limits at 10 kHz (decisions row
  "G0 burst limit at 10 kHz"; SKR 14, EBB36 25) and the 10 kHz housekeeping
  numbers (row "Housekeeping in a 10 kHz G0 burst image"). The G0 burst
  motion tick is 10 kHz (800 device ticks, guard budget 700) since
  2026-11-30; nothing has run on hardware at that rate.
- **Equipment:** SKR Mini E3 V3.0 on USB, J-Link for resets, drivers held
  off by the bench images (no motor, heater or fan driven). Bench images
  only, then the normal image at the end.
- **Do** (in `fw/` of the commit under test; `$CLI` =
  `target/release/kiseki-cli` of the same commit, built with
  `cargo build --release -p kiseki-cli`, run from the repo root):

  ```sh
  # (1) plain bench image: advertises the build's own limit (14 on the SKR)
  CARGO_TARGET_DIR=target-burst cargo build-fw btt-skr-mini-e3-v3.0 --board --features bench-stream
  # (2) sweep bench image advertising 25 (own build hash)
  CARGO_TARGET_DIR=target-burstsweep cargo build-fw btt-skr-mini-e3-v3.0 --board --set burst-limit=25 --features bench-stream
  # (3) idle tick statistics: normal image with tick-profile
  CARGO_TARGET_DIR=target-prof cargo build-fw btt-skr-mini-e3-v3.0 --board --features tick-profile

  # flash (1):
  $CLI --serial $DEV identify          # motion_tick_ticks 800, max_steps_per_tick 14, bench true
  $CLI --serial $DEV bench stream --profile all --seconds 20 | tee profile-all.txt
  # flash (2), reset, then the whole sweep; on a guard trip the CLI prints
  # the series not run and the exact command to continue with after a reset:
  $CLI --serial $DEV identify          # max_steps_per_tick 25
  $CLI --serial $DEV bench stream --profile s --seconds 10 | tee sweep.txt
  #   (after a trip: probe-rs reset --chip STM32G0B1RE, then the printed
  #    `bench stream --profile s ... --series ...` command, appending to sweep.txt)
  # one series alone, e.g. the four-motor ones:
  $CLI --serial $DEV bench stream --profile s --seconds 10 --series steady4 --series rev4
  # during the last passing steady4 run, in a second shell for 30 s:
  #   for i in $(seq 300); do $CLI --serial $DEV identify >/dev/null || echo FAIL; done
  # flash (3), reset, attach for 75 s (first 10 s window and six later ones):
  probe-rs attach --chip STM32G0B1RE target-prof/thumbv6m-none-eabi/release/kiseki-fw-stm32 | tee idle.log
  #   write 0 to DEMCR and reset after the attach (fw/README.md)
  # end: flash the normal image (`cargo build-fw btt-skr-mini-e3-v3.0 --board`), identify.
  ```

- **Pass:** image (1): profiles a, b, c (four motors reversing at 14
  steps per tick) and d with no fault, final positions bit-exact, `motion
  ticks lost` 0, guard not tripped, typical tick <= 700; for profile c at
  14 steps (4 motors) also record the longest tick, the count of ticks
  over the period (`over`) and the longest entry lateness: no `Late`
  (the longest tick may exceed 700 where it carries the thermal chore,
  see the predictions; it must not repeat 8 in a row or push a 64-tick
  window mean over 700); the idle tick's first-window spike recorded
  at about 800 (ksk-t4b7); the 300 identify requests all answered. Sweep (2): the verdicts per run as in #73 (now
  against 700 of 800).
- **Predictions** (device ticks, the fitted model WITHOUT its margin;
  predictions, not acceptance figures): steady sweep typical (all motors
  the same count, no DIR change) `190 + 42 k + 8 N`: one motor 232 + 8 N
  (25: 432), two 274 + 8 N (25: 474), three 316 + 8 N (25: 516), four 358
  + 8 N (25: 558): **every series passes up to 25**; reversing four at 25
  about 568 (+ `dir`). Profile c at 14 on image (1): about 480. Idle: the
  same device-tick costs as at 20 kHz, so steady-state maximum about 255
  of 800 (thermal chore) and a one-time spike of about 400 of 800 in the
  first 10 s after reset (ksk-t4b7). With the margin the model gives four
  motors at 14 = 593 (the advertised limit's bound, 600): a typical
  (running-mean) tick. The tick that carries the thermal chore adds about
  190 device ticks over the typical idle tick (idle max 255 against
  typical 63, #73), so profile c at 14 is expected to show a longest tick
  of about 750-785, above the 700 budget and close to the 800 period, and
  #73's isolated tick-max spikes (200-270 above the mean) can push it
  over. That is not a fault: the guard needs 8 overruns in a row or a
  64-tick window mean over 700, and `Late` needs 3 overrunning ticks in a
  row; the thermal chore runs once in eight ticks.
- **Then:** refit `G0_BURST_COST` from the 10 kHz table (#73's procedure;
  `dir` from the reversing row now that it should pass) and set the
  advertised limits (decisions row) from the measured highest clean passes.
- **Output to keep:** `profile-all.txt`, `sweep.txt` (every continuation),
  `idle.log`, the `identify` outputs, image paths and the `burst-limit`.

- **Result 2026-12-01 (bench run on `main` 3ae2e1b1; full report with tables:
  `~/.cache/kiseki-bench-checkpoint/RESULTS-bench186-2026-12-01.md`; the
  sweep, idle and profile parts ran, the 300 identify requests did not;
  nothing checked off):**
  - Image (1), profiles a, b, d: no fault, bit-exact, typical 140-148, 205-315, 134-141,
    no overrunning tick. Profile c (4 motors x 14, reversing): typical 460-483 (prediction
    about 480) but **18 motion ticks lost, 2101 ticks over the period, longest tick 1738,
    entry lateness from own overrun 970**; guard not tripped, no `Late`, bit-exact. Fails the
    "no lost ticks / longest tick" criterion; the longest ticks are segment-start ticks (fast
    path 1637; usb-handle and segment-request lock holds about 5465). FAILED.
  - Sweep (image 2, advertises 25): steady 1, 2, 3 and 4 motors all clean to 25 (typical
    at 25: 433, 473, 511, 552; longest 624, 658, 713, 739; 0 over). Reversing 4: highest
    clean pass 7; 8 passed on retry only (first run longest 1513, 1 tick lost); 15 failed
    twice (1 and 3 ticks lost, longest 1720, 1724). Fits (device ticks): steady slope 7.7-8.0
    per step, intercepts 234.6, 280.9, 313.0, 357.5 for 1-4 motors (the fitted model's margin
    is 14, 52, 92, 129 ticks above the measurements at k=1..4); reversing 4 intercept 374.3.
  - Idle (tick-profile image): steady max 255-256 of 800; boot-window spike 394 (m-intake
    252) AND the second window 402; both then gone. Not confined to the first window.
  - Not done: the 300 concurrent `identify` requests (the CLI opens the port exclusively,
    "Device or resource busy"; 0 of 300 reached the device). Normal image restored,
    identifies (800, 14, bench false).
  - Diagnosis and fix (ksk-dphk, 2026-12-01, simulator and host only): the long ticks are
    ticks with two samples per motor across the reversal; the single burst buffer emitted
    the whole buffer at each reversing motor (five bursts of 14 for four motors), and the
    due rule read `now` after the intake, so the start phase decided whether samples doubled
    up. Now at most two bursts per tick and samples due on the tick's scheduled time; SKR
    limit 12. Re-run as #188 and #189.

## 187. X/Y motion and homing on the Ender 3 at 10 kHz (needs the user)

**Image:** the config's image, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** that the 10 kHz G0 burst tick moves and homes the real
  printer as the 20 kHz build did (the hardware session of 2026-11-30 homed
  and moved X/Y at 20 kHz). Needs the user at the printer.
- **Equipment:** the Ender 3 with the SKR Mini E3 V3.0, VM on, the
  hardware-session config `configs/printers/ender3-hwtest.kdl`.
- **Do:** the config's image (`cargo build-fw configs/printers/ender3-hwtest.kdl --device main`, flash), then the
  same steps as the hardware session: `kiseki-cli --config
  configs/printers/ender3-hwtest.kdl machine`, `identify` (expect `motion_tick_ticks
  800`, `max_steps_per_tick 12` since ksk-dphk), home X and Y, then
  `kiseki-cli --config configs/printers/ender3-hwtest.kdl gcode configs/printers/hwtest-xy-square.gcode`.
- **Expected:** homing X/Y as at 20 kHz; the trigger is sampled every
  100 us (was 50 us), so the reported trigger position is quantised to
  one tick of travel: 5 um at the 50 mm/s first approach, 0.5 um at the
  5 mm/s second approach (was 2.5 um and 0.25 um), well below one
  microstep (12.5 um); repeated homing agrees within a microstep. The
  square closes on the start position; no fault; motor sound may differ
  (steps clumped per 100 us instead of 50 us). Record anything audible.

## 188. Profile c at the limit on the two-burst firmware, repeated (ksk-dphk)

- [ ] **Closes:** that a tick with two samples per motor across a reversal
  is at most two bursts on hardware and loses no motion tick at the SKR's
  advertised limit (decisions rows "G0 burst limit at 10 kHz", "Due
  samples against the tick's scheduled time"; `StepBuffer` two banks;
  the SysTick grid of `tick_grid`, which the simulator cannot check: it
  models no entry jitter). On a timed image the same rule moves sample
  hand-over by up to one tick (decisions row); #172-style timed numbers
  were taken with the old rule.
  #186 lost 18 ticks here at 14 with the old buffer.
- **Equipment:** SKR Mini E3 V3.0 on USB, J-Link for resets, drivers held
  off by the bench image (no motor, heater or fan driven). Optional: the
  logic analyser on the step mirror pins.
- **Do** (in `fw/` of the commit under test; `$CLI` as in #186):

  ```sh
  CARGO_TARGET_DIR=target-burst cargo build-fw btt-skr-mini-e3-v3.0 --board --features bench-stream
  # flash it:
  $CLI --serial $DEV identify      # motion_tick_ticks 800, max_steps_per_tick 12, bench true
  $CLI --serial $DEV bench stream --profile c --seconds 20 --repeat 10 | tee rev-limit.txt
  # in parallel, the firmware log (10 s lines, includes the burst counters):
  probe-rs attach --chip STM32G0B1RE target-burst/thumbv6m-none-eabi/release/kiseki-fw-stm32 | tee rev-limit.log
  #   write 0 to DEMCR and reset after the attach (fw/README.md)
  # optional analyser image: --set step-mirror=PB5,PB8,PB9 ... --features bench-stream,
  #   at a reversal tick at most two step bursts with the DIR edges between them
  ```

- **Pass:** each of the ten runs (each a new start phase): no fault,
  bit-exact, `motion ticks lost` 0, guard not tripped, longest tick under
  1600 (two periods; model of the reversal tick 1192 at 12, which may
  already hold one chore: `segment` came from a measured tick that
  included its chore, so add none), and every 10 s log line `burst ticks: most emits in one tick`
  at most 2. Record per run the longest tick, `over`, the entry lateness
  from own overrun, and the log's count of ticks with a motor stepping
  twice (expected small and the same order across runs: the start phase
  no longer decides it).
- **Output to keep:** `rev-limit.txt`, `rev-limit.log`, the identify output.

  - Result 2026-12-01 (bench, `main` b882eb77, drivers off): PASSED. Profile c at
    12 (10 x 20 s) and at 14 (5 x 20 s, `--set burst-limit=14` image): no fault, bit-exact,
    0 motion ticks lost, guard not tripped, 0 ticks over two periods; longest tick 774-849
    at 12 and 790-841 at 14 (0-2 ticks over one period; #186 at 14: 18 lost, longest 1738,
    2101 over); typical 489-495 at 12, 506-515 at 14 (#186: 466); entry lateness from own
    overrun max 127. The firmware log (24 and 11 windows): most emits in one tick 1, ticks
    with a motor stepping twice 0. So the two-burst catch-up path was never exercised: the
    1192/1224 model ticks are untested. Typical tick is about 40 higher than #186 (not
    explained). Idle (tick-profile): steady max 265 (was 255), boot window 408, second
    window 265 (spike gone). Not done: analyser. Details:
    `~/.cache/kiseki-bench-checkpoint/RESULTS-bench188-2026-12-01.md`.

## 189. Reversing four-motor series on the two-burst firmware, repeated (ksk-dphk)

- [ ] **Closes:** where four motors reversing together now lose ticks
  (the `segment` term of `G0_BURST_COST` and the SKR limit 12, PROPOSED);
  #186's `rev4` series failed intermittently from 8 and at 15 with the old
  buffer.
- **Equipment:** as #188, the sweep image advertising 25.
- **Do:**

  ```sh
  CARGO_TARGET_DIR=target-burstsweep cargo build-fw btt-skr-mini-e3-v3.0 --board --set burst-limit=25 --features bench-stream
  # flash it:
  $CLI --serial $DEV identify      # max_steps_per_tick 25
  $CLI --serial $DEV bench stream --profile s --seconds 10 --series rev4 --repeat 3 | tee rev4.txt
  # firmware log alongside as in #188 (rev4.log)
  ```

- **Pass:** in each of the three series, every N up to 12 a clean pass
  (no lost tick, longest tick under 1600) and the log's most emits per
  tick at most 2 throughout. Record the highest clean pass per repeat and
  the longest tick per N; the model predicts the reversal tick 1000 +
  16 N, up to one chore included (`segment` is a residual of a measured
  tick that held its chore; 13: 1208, over the 1200 budget; a lost tick is
  expected only past two periods, about N = 37 by the model, so passes
  above 12 are likely and do not raise the limit by themselves).
- **Then:** refit `segment` (longest tick of the reversal rows minus the
  model's two-burst tick, over four motors) and set the SKR limit from
  it (decisions row).
- **Output to keep:** `rev4.txt`, `rev4.log`.

  - Result 2026-12-01 (bench, `main` b882eb77, sweep image advertising 25, drivers off):
    PASSED for the entry's criterion, `segment` NOT refitted. Three series of rev4: every N
    from 1 to 25 a clean pass in all three (highest clean pass 25); no lost tick; longest
    tick 685-929 (N=12: 825/787/775; N=25: 929/878/875); log: most emits per tick 1, ticks
    with a motor stepping twice 0 throughout. Because no two-sample tick occurred, the
    reversal-tick term of the model was not measured and the limit 12 cannot be refit from
    this data. Steady 4 (regression): typical 491 at 12, 507 at 14 (#186 464), 594 at 25
    (#186 552), longest 684/716/789, all clean. Details:
    `~/.cache/kiseki-bench-checkpoint/RESULTS-bench188-2026-12-01.md`.

## 196. Daemon on the SKR: bring-up, status, absent device (ksk-dbvq)

**Image:** the config's image, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** `kiseki-daemon` without `--sim` owns the real device
  (slice 2, `docs/daemon-proposal.md` section 13): bring-up over USB,
  status with device presence, `no-device` and the 2 s retry.
- **Equipment:** the Ender 3 with the SKR on USB, the config's image
  (`cargo build-fw configs/printers/ender3-hwtest.kdl --device main`; the
  daemon has no escape hatch, a mismatching image is `no-device` with the
  refusal as `last_error`); printer config `configs/printers/ender3-hwtest.kdl`
  (its USB id). Stop the daemon before reflashing (`docs/user/09-daemon.md`).
- **Do:**

  ```sh
  cargo build --release -p kiseki-daemon -p kiseki-cli
  D=target/release/kiseki-daemon; C="target/release/kiseki-cli --daemon $XDG_RUNTIME_DIR/kiseki.sock"
  # (a) board unplugged (USB out, printer off):
  $D --config configs/printers/ender3-hwtest.kdl &      # stderr: "bring-up failed: ... not found"
  $C status                                     # no-device, last error names the USB id
  # (b) plug the USB cable in, printer on; within about 2 s:
  $C status                                     # idle; machine configured; device main: connected
  ```

- **Pass:** (a) `no-device` with the reason; the daemon log shows one
  bring-up error, not one every 2 s; (b) `idle` within 3 s of the board
  enumerating, `machine configured (motors released)`, both thermistors
  at room temperature in `status`, no driver energised (shafts turn by
  hand), no heater on. If the link threads' real-time priority is refused
  (no RLIMIT_RTPRIO), one warning per thread in the log and nothing else.
- **Output to keep:** daemon stderr, both `status` outputs.

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** `kiseki-daemon` without `--sim` connected `main` and `eddy`; `status` idle, both devices connected; real-time priority refused (`OS(1)`), threads ran normally. Not done: the absent-device retry.

## 197. A move and a console line through the daemon (ksk-dbvq) (needs the user)

**Image:** the config's image, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- **Energised:** X and Y drivers enabled; X and Y home and move. No
  heater, no Z, no E.

- [ ] **Closes:** queued commands reach the real device through the
  daemon: enable, home, a move, `M114`.
- **Equipment:** as #196, the printer's bed clear, a hand on the power
  switch.
- **Do:** with the daemon of #196 up:

  ```sh
  $C enable
  $C home x y
  $C gcode G1 X50 Y50 F3000
  $C gcode M114
  $C status
  ```

- **Pass:** X and Y home as with `kiseki-cli --config ... machine home`;
  the toolhead moves to X50 Y50 and stops; `M114` and `status` say
  X 50.000 Y 50.000; nothing else moves; no fault.

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** `enable`, `home x y`, `gcode "G1 ..."` (X/Y and Z moves) through the daemon moved as commanded.

## 198. Emergency stop latency on real USB (ksk-dbvq) (needs the user)

- **Energised:** X and Y drivers enabled; X and Y home and move (a long
  move is stopped). No heater, no Z, no E.

- [ ] **Closes:** the PROPOSED 100 ms target of the daemon's `estop`
  (frame to every device's halt acknowledged) on the SKR over USB, and
  the longest machine-lock hold seen in a session (the OPEN worst case).
- **Equipment:** as #197; optional: the logic analyser on a STEP pin
  (EXP1 header not needed; the X STEP test point) for the wire-to-stop
  time.
- **Do:**

  ```sh
  $C gcode G1 X20 Y20 F6000
  $C gcode G1 X200 Y200 F1200 &      # a long slow move, not waited for
  sleep 2; time $C estop              # wall time of the whole client call
  $C status                           # faulted: emergency stop (api); motors released in ...
  $C recover; $C home x y
  # Repeat three times, then once with SIGUSR1 instead of the CLI:
  kill -USR1 $(pidof kiseki-daemon)
  # State document: the session's longest machine-lock hold
  echo '{"id":1,"method":"state.get"}' | nc -U $XDG_RUNTIME_DIR/kiseki.sock | grep -o '"lock_hold_max_s":[0-9.e-]*'
  ```

- **Pass:** each `estop` answered `halted: true` within 100 ms of `time`'s
  real (the client's connect and hello included; record each value); the
  toolhead stops at once and stays; motors stay energised until the
  release timeout; `lock_hold_max_s` recorded (a homing holds the lock for
  its approach: up to the homing time; the stop does not wait for it, the
  abort flag ends it). With the analyser: last STEP edge within one motion
  tick of the halt frame on USB (record).
- **Output to keep:** the `time` values, `status` after each stop, the
  `lock_hold_max_s` value.

## 199. Unplug and replug USB under the daemon (ksk-dbvq) (needs the user)

- **Energised:** X and Y drivers enabled; X and Y home and move, and a
  move is cut by pulling the cable. No heater, no Z, no E.

- [ ] **Closes:** a lost link while idle and mid-move: the machine faults
  with the device's link failed, nothing reconnects by itself,
  `reconnect` brings the board back; the device side stops on its own.
- **Equipment:** as #197, heaters off (no heater is switched in this
  test).
- **Do:**

  ```sh
  $C enable; $C home x y
  # (a) idle: pull the USB cable
  $C status          # faulted (link lost); device main: link lost
  # wait 10 s: status still faulted; motors released by the board's
  # host-loss timeout (5 s): shafts turn by hand
  # (b) plug the cable back in:
  $C status          # still faulted (no automatic reconnect)
  $C recover         # refused: link lost
  $C reconnect       # bring-up: machine configured (motors released)
  # (c) mid-move: $C gcode G1 X200 Y200 F1200 &  then pull the cable
  ```

- **Pass:** (a) `faulted` within 1 s of the pull, the reason names the
  link; drivers released by the board within about 5 s (host-loss
  timeout); (b) no bring-up until `reconnect`; `reconnect` answers within
  a few seconds and `status` is `idle` with the device connected;
  (c) motion stops at the pull or once the segments already queued on
  the board have run (record which and how far it went past the pull),
  then the same as (a) follows.
- **Output to keep:** daemon stderr, `status` at each step.

## 200. Daemon shutdown and kill on hardware (ksk-dbvq) (needs the user)

- **Energised:** X and Y drivers enabled and homed; the hotend heater to
  50 °C only in the optional heater part, once #45 (IWDG) has passed.
  No Z, no E.

- [ ] **Closes:** SIGTERM leaves heaters off and drivers released; a
  SIGKILL is covered by the device (host-loss timeout).
- **Equipment:** as #197; for the heater part a hotend target of 50 °C
  only once #45 (IWDG) has passed, otherwise without a heater.
- **Do:**

  ```sh
  $C enable; $C home x y
  kill -TERM $(pidof kiseki-daemon)     # (a) idle
  # restart the daemon, enable and home again, then:
  kill -KILL $(pidof kiseki-daemon)     # (b)
  # restart, then (c): $C estop; kill -TERM ...; restart again
  ```

- **Pass:** (a) the daemon exits within 2 s, drivers released at once
  (shafts turn), the socket file is gone; (b) drivers released by the
  board within about 5 s of the kill (host-loss timeout), board LED as for
  a lost host; a new `kiseki-daemon` comes up `idle` with the
  `HostLost` fault reported and cleared as a warning in its event log;
  (c) after the estop the restarted daemon comes up `faulted` (emergency
  stop latched before the daemon restarted), refuses `enable` and is
  `idle` only after `recover`.
- **Output to keep:** daemon stderr of both runs, the restart's events.

## 201. systemd user unit (ksk-dbvq)

- [ ] **Closes:** `docs/user/examples/kiseki-daemon.service` starts the
  daemon at login and stops it cleanly.
- **Equipment:** the host machine of the printer.
- **Do:** install the unit as its header says; `systemctl --user start
  kiseki-daemon`; `$C status`; `systemctl --user stop kiseki-daemon`.
- **Pass:** `idle` after start; stop takes under 15 s, drivers released,
  socket removed; `journalctl --user -u kiseki-daemon` shows the daemon's
  stderr.

## 210. BTT Eddy USB: boot and USB enumeration (ksk-aqh1)

Order for the Eddy USB: #210, #211, #217, #212, #218, #213, #219, #214,
#215, #216. Every test needs the user to plug, press BOOTSEL or look; #216
needs the user at the printer. RP2040 image of `fw/kiseki-fw-rp`
(default 100 kHz with internal pull-ups, `docs/rp2040.md`), flashed by the
build tool through the ROM bootloader (#233 first: it is the first flash
of the board; afterwards #234's re-flash through the running image).
Nothing else connected to the Eddy USB but the host's USB.

- [ ] Flashed by #233 (`cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"'
  --flash --usb-path <its port>` with BOOTSEL held at plug-in; if the tool
  cannot be used, the manual way: `cargo build-fw btt-eddy-usb --board`
  writes the UF2 next to the ELF, copy it to `RPI-RP2`); the board leaves
  BOOTSEL mode by itself;
  expected a CDC-ACM device `Kiseki device`, VID 1209 PID 0001, serial
  number = a device id derived from the flash unique id, stable across
  power cycles. If it does not boot: the second-stage bootloader
  (`boot2-generic-03h`) against the flash part (the user stated a flash
  clock divider of 4; check what embassy-rp's generic stage 2 uses).
- [ ] With a debug probe on SWD (optional): the boot log lines (board, device
  tick 1 MHz, motion tick 10 kHz, reset cause, watchdog on, no system
  clock error, probe bus 100 kHz with internal pull-ups).
- [ ] Unplug and replug 5 times, close and reopen the port 5 times: it
  enumerates each time; no watchdog reset (system info reset cause).

**Result 2026-12-02 (hardware session, BTT Eddy USB alone on USB port 7-1.2, main 7c382460, default image, build hash e87deff6430b32ec):** boots after the flash of #233 (embassy-rp's generic 03h stage 2 works with this flash part): CDC-ACM `Kiseki device`, manufacturer `Kiseki`, 1209:0001, serial number `eddy` (the baked `--device-id`, not an id derived from the flash unique id: the entry's expectation is out of date), `/dev/serial/by-id/usb-Kiseki_Kiseki_device_eddy-if00`; the kernel notes `not running at top speed` (full speed, expected). It enumerated after each of three flashes. Not done: the replug and reopen repeats (need the user), the SWD log.

## 211. BTT Eddy USB: identify and system info

- [ ] `kiseki-cli --serial PATH identify`: schema hash equal to the host's,
  board hash = `btt-eddy-usb`'s, link USB, `tick_rate_hz` 1000000,
  `motion_tick_ticks` 100, no motors, `max_steps_per_tick` 0,
  `max_message` 512, one probe, one ADC channel.
- [ ] `system info`: bootloader `RomUsb`, watchdog true, reset cause
  `power` after plugging in; after pressing a reset button or a debugger
  reset, `pin` (CHIP_RESET HAD_RUN / HAD_PSM_RESTART).

**Result 2026-12-02 (hardware session, BTT Eddy USB alone on USB port 7-1.2, main 7c382460, default image, build hash e87deff6430b32ec):** `identify`: schema hash 540fa43e8c9936a8 compatible, protocol 12, board hash e87deff6430b32ec, link Usb, `tick_rate_hz` 1000000, `motion_tick_ticks` 100, motors 0, `max_steps_per_tick` 0, `max_message` 512, queue depth 2, groups 2, `uid_hash` 2188297176596290489; `kiseki/thermal/info`: `adc_channels` 1, 12 bits, oversample 16, watchdog true. PASSED. System info (printed by `identify`; there is no `system` command): bootloader `RomUsb`, watchdog true. FAILED: the reset cause after the ROM's REBOOT is `independent_watchdog` with the hung-firmware warning (bean ksk-a3rq); the cause after a power-on or a pin reset was not observed. Cosmetic: `identify` prints a `Katapult CAN UUID` line for this USB RP2040 board. Fixed and re-run the same day (ksk-a3rq, branch fix-a3rq): after a flash from BOOTSEL and after a re-flash through the running image the cause is `software`, no warning; a test image that hangs 10 s after boot (not kept) comes back with `independent_watchdog` and the warning. Still not observed: power-on and pin reset.

## 212. BTT Eddy USB: clock exchange quality

- [ ] Clock exchanges for 10 min (the host's clock model as in the SKR's
  clock test): record the rate error (ppm, the 12 MHz crystal) and the
  model's stated uncertainty; expected comparable to the SKR's (the 1 µs
  tick adds at most 1 µs of quantisation). Pass: uncertainty below 100 µs
  after the model settles; record the value.

**Result 2026-12-02 (hardware session, BTT Eddy USB alone on USB port 7-1.2, main 7c382460, default image, build hash e87deff6430b32ec):** one default `clock` run only (50 exchanges): +2.08 ppm, max residual 456 ticks (456 us). The 10 min run with the host's clock model was not done (it needs a printer config with this device, which also brings up the mainboard).

## 213. BTT Eddy USB: LDC1612 chip id and raw readings on GPIO20/GPIO21

The pins (I2C0, GPIO20 SDA, GPIO21 SCL) are user-stated, the address 0x2A
confirmed by this test. After #217; the image and config as #217 decided (default 100 kHz,
internal pull-ups).

- [ ] `eddy-probe` configuration from a printer config with
  `eddy-probe "eddy" sensor="eddy:LDC"`, `i2c-khz 100`, `i2c-internal-pull-ups
  #true` and `reference-clock "external" hz=12_000_000`: the device logs
  the LDC1612 ids (0x5449/0x3055); a `Nack` result means another address
  (try 0x2B) or wrong pins. A config without the two bus lines is refused
  (`Bus`, the log names the image's mode).
- [ ] Raw readings with the coil in air, then over the bed at about 5, 2
  and 0.5 mm: values change monotonically; no `Bus` readings over 10 min of
  streaming; record the sample rate seen by the host (expected 250/s). Read the
  device's poll timing after it (`eddy-probe` prints "eddy probe polls with
  data"): record it as in #217. **Fail:** a maximum poll duration above
  3 000 µs (as #195: the bus is too slow for the latency budget).
- [ ] With a scope (optional): SCL at 100 kHz, rise time.

**Result 2026-12-02, second part (hardware session, Eddy USB on its own USB cable, not mounted, lying on the bench; SKR in the Ender 3 as `main`; `configs/printers/ender3-eddy-usb-hwtest.kdl`, branch eddy-usb-hw1):** the device reports the LDC1612 ids 0x5449 0x3055 at address 0x2A on GPIO20/GPIO21 (address and pins confirmed). Coil in air, not moved: 3134.5 kHz (DATA about 35059400), spread +-10..17 Hz over 25 samples; about 250 polls with data per second (2537 in 10 s, 15036 in 60 s); no bus error in runs of 10 to 60 s. Poll timing, steady windows: 100 kHz internal pull-ups 1698..2981 us (typical 1860), longest interval 3656 us; 400 kHz external 523..2366 us (typical 753; another window 540..2935), longest interval 2773 us. The first window after bring-up is longer every time (maximum 3692..4143 us, interval up to 5079 us): above the 3 000 us bound, start-up only. The maximum near 2.9 ms does not depend on the bus clock, so it is not the bus (not investigated). One first reading showed `+- 0.0 Hz` over 25 samples (not investigated). Not done: readings against distance (5, 2, 0.5 mm), the 10 min stream, the refusal of a config without the bus lines, a scope.

## 214. Two devices: SKR Mini E3 + BTT Eddy USB bring-up

- [ ] A printer config with `device "main"` (SKR) and `device "eddy"`
  (Eddy USB), the probe on `eddy:LDC`, Z homing by the probe: `machine`
  brings up both devices, both clock models settle, `eddy-probe` reads a height
  after calibration (`docs/eddy-probe.md`, "User procedure").

**Result 2026-12-02, second part (hardware session, Eddy USB on its own USB cable, not mounted, lying on the bench; SKR in the Ender 3 as `main`; `configs/printers/ender3-eddy-usb-hwtest.kdl`, branch eddy-usb-hw1):** both devices come up from one config (`machine configured`), `main` flashed with the config's image first; clock models after about 30 s: main -14.3 ppm, uncertainty 75 us; eddy +36.6 ppm, 191 us (at the first status: +69 ppm / 387 us and -298 ppm / 617 us). The probe is read through the session (#213). Not done: Z homing by the probe, calibration (the probe is not mounted).

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** both devices came up under the daemon from one config (`machine configured`), probe ids 0x5449 0x3055, free reading 3135.0 kHz +-9..14 Hz with the bed out of range. Calibration and Z homing by the probe done (96, 216). Clock models not read through the daemon; see ksk-y5oo.

## 215. Relayed-trigger latency, Eddy USB to the SKR (drivers off first)

- [ ] Bench, Z driver held off (or a bench image): arm a probe stop group
  with the SKR's Z motor as member and trigger it by bringing metal to the
  coil; record the Eddy's sample tick, the SKR's stop tick (both mapped to
  host time) and the host arrival times of `Triggered` and of the relayed
  stop. Repeat 50 times and record the distribution. No pass bound: the
  estimate in `docs/rp2040.md` (relay part about 1.5 ms typical, 3.7 ms
  worst) and the simulator's 4.2 ms model different things and agree only
  roughly; investigate anything above 10 ms (the keepalive's 50 ms is the
  hard bound).

## 216. Z homing through the relay on the Ender 3 (needs the user)

The probe approach since ksk-k3gr: one continuous triggered move while
the reading is far, stopped by the device at the range entry height
(about 4 mm), then checked steps of at most 1 mm (`docs/eddy-probe.md`
"The far move", "Approach bounds"); with Z unhomed the bound is the Z
travel plus 2 x retract (254 mm on the bench config, which sets no
`home-max-approach`), so homing works
from any height, and a probe that never triggers is not stopped by
distance before the bed (accepted trade-off). Every Z step in one
interactive `machine` session (the Z session rule of the eddy section).

- [ ] First at reduced Z run current (half the config's), then normal:
  after #214 and #215, `home z` at 5 mm/s, then at 3 mm/s, 10 times each;
  record the reported stop latency and overshoot (simulator: 4.2 ms;
  the entry stop's overshoot about speed x latency, 0.02 mm at 5 mm/s)
  and the repeatability of the homed Z (paper test or a dial gauge),
  starting from about 20 mm. The user watches with a hand on the power
  switch; a probe that never triggers is not stopped before the bed
  (the Z travel bound), so stop it by hand if the nozzle reaches about
  2 mm without stopping.

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** with the stepped approach (before ksk-k3gr). 3 mm/s, 250 us clock limit: 7 of 9 homed, 2 FAULTED on the Eddy USB's clock model (348 and 289 us): ksk-94fx (limit 350 us per device, refusal instead of fault). After that: 15 homed, then 1 FAULTED `StopUnconfirmed([0])` (a trigger between the two disarms, reproduced on the simulator; ksk-94fx at-rest case, ksk-38qu). With that built in: 40 of 40 at 3 mm/s (2.6 to 2.9 s each) and 20 of 20 at 5 mm/s (2.1 to 2.3 s). No stop latency or overshoot figures: the daemon prints none. Not done: reduced run current, a dial gauge.

## 217. BTT Eddy USB: are there external I2C pull-ups? (first bus test)

Before any I2C traffic at the default settings: decides the bus clock.
Image built and flashed with `cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"'
--config-node 'eddy-probe "p" sensor="main:LDC" { i2c-khz 100 }' --flash` (internal pull-ups off, 100 kHz;
the re-flash of #234 through the running image).
Since ksk-m73k the board file records the result (`eddy-probe "LDC"`:
`i2c-khz 400`, `i2c-internal-pull-ups #false`), and a plain
`cargo build-fw btt-eddy-usb --board` builds that bus mode; the commands
here still name their own probe node, which stands instead of the board's.

- [ ] The image logs the idle levels at start, before any traffic
  (`ldc1612 bus idle levels: SCL high .., SDA high ..`; SWD probe for the
  log). Without a probe for the log: configure the probe with a config
  saying `i2c-khz 100` and no `i2c-internal-pull-ups` and read the result.
- [ ] Idle SCL and SDA high and the chip id read (`ldc1612: at 0x2a`):
  external pull-ups exist; then build an `eddy-probe` `--config-node` with `i2c-khz 400` and
  `i2c-internal-pull-ups #false`, repeat #213 at 400 kHz, and record it in the board
  file and `docs/rp2040.md`. Lines low or `Bus`/`Nack`: no external
  pull-ups; keep the default image (100 kHz, internal).
- [ ] Poll timing without a scope (ksk-yr89): with the probe configured,
  `machine "eddy-probe"` twice (the second shows the window since the first):
  record the poll duration min/typical/max and the longest interval. At
  100 kHz with a 10 µs bit a poll with data is about 1 410 µs (SCL period
  about typical / 141); on internal pull-ups up to about 2 400 µs. The
  interval must stay at most max(2 000, max + 500) + 500 µs.
- [ ] With a scope (optional): rise time with internal pull-ups only; 400
  kHz needs it under 300 ns, which 50-80 kOhm (datasheet 5.5.3.4) cannot
  give with any real bus capacitance.

**Result 2026-12-02, second part (hardware session, Eddy USB on its own USB cable, not mounted, lying on the bench; SKR in the Ender 3 as `main`; `configs/printers/ender3-eddy-usb-hwtest.kdl`, branch eddy-usb-hw1):** EXTERNAL PULL-UPS EXIST. Image with `--eddy-probe-pullups external` at 100 kHz and a config without `i2c-internal-pull-ups`: chip ids read, readings as with the internal pull-ups, poll 1711..2908 us (typical 1845), the same as with them on (so the 1 840 us typical against the estimated 1 410 us is not the pull-ups). Then 400 kHz external: ids read, typical poll 690..750 us, 15036 polls in 60 s without a bus error. The bench config stays at 100 kHz with the internal pull-ups on until ksk-ekpa is fixed (the 400 kHz / external image has the same build hash as an image with no options), and the board runs that image. The idle-level log line was not read (no SWD probe), no scope.

## 218. BTT Eddy USB: coil thermistor at room temperature

- [ ] Printer config with `temperature-sensor "coil" sensor="eddy:TH0" {
  sensor-type "ntc-100k-3950" }`: the reported temperature is within 3 °C
  of a room thermometer after 10 min unpowered-coil idle. A reading off
  by more (for example about 10 °C) points at another pull-up than the
  assumed 4.7 kOhm: measure it (power off, resistance from GPIO26's net to
  3.3 V) and fix `pullup-ohm` in the board file. Warming the coil board by
  hand raises the reading.

**Result 2026-12-02, second part (hardware session, Eddy USB on its own USB cable, not mounted, lying on the bench; SKR in the Ender 3 as `main`; `configs/printers/ender3-eddy-usb-hwtest.kdl`, branch eddy-usb-hw1):** coil 34.8..35.8 °C while the SKR's two thermistors in the same room read 23.5 and 24.4 °C: about 11 °C high, powered and running (not after 10 min unpowered). UNDECIDED between self-heating of the small board and another pull-up than 4.7 kOhm (the reading at a true 24 °C would fit about 7.7 kOhm): needs the resistance measurement or a reading right after a cold plug-in. Later the same session: the reading kept rising slowly (37.3..37.9 °C about 40 min after the first flash) and did not fall in 3 min with the probe left unconfigured (whether the LDC1612 still drove the coil then is not known: the session before had configured it). User (2026-12-02): the pull-up should be 4.7 kOhm and the coil, not the board, may be what warms; `pullup-ohm` stays 4700 until shown otherwise.

## 219. BTT Eddy USB: reboot into the ROM bootloader by software (ksk-cmut)

- [ ] `kiseki-cli --serial PATH bootloader`: the reply says `RomUsb`, the
  CDC-ACM device disappears and the `RPI-RP2` drive appears within 2 s
  without pressing BOOTSEL; then `cargo build-fw btt-eddy-usb --board
  --config-node 'link "usb" id="eddy"' --flash --usb-path <its port>` flashes it and it
  reboots into it (or copying the UF2 by hand);
  `system info` then reports a fresh reset (not a watchdog timeout).
- [ ] With the probe configured and streaming: the same; the host sees the
  session end (no fault on the SKR when no stop group is armed).

**Result 2026-12-02 (hardware session, BTT Eddy USB alone on USB port 7-1.2, main 7c382460, default image, build hash e87deff6430b32ec):** through the flash tool, not `kiseki-cli bootloader`: see #234 (the reboot request reaches the ROM bootloader on the same port without BOOT; the cause after the flash reads as a watchdog timeout, ksk-a3rq). The streaming case was not done.

## 220. Config reload with the SKR attached (ksk-2j7t) (needs the user)

**Image:** the config's image, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- **Energised:** X and Y drivers enabled and homed before the reload
  (the reload releases them). No heater, no Z, no E.

- [ ] **Closes:** `config.reload` and SIGHUP against a real device: an
  unchanged file does nothing, a broken file leaves the running session
  untouched, a changed file ends the session (every device halted,
  motors released) and brings the board up again with the new config;
  a reload after an `estop` comes up halted and latched.
- **Equipment:** as #197 (`$C` is `kiseki-cli --daemon`); a copy of
  `configs/printers/ender3-hwtest.kdl` the daemon was started with, to edit.
- **Do:**

  ```sh
  $C enable; $C home x y
  $C reload                    # (a) unchanged
  # (b) break the copy (a misspelt node name), then:
  $C reload; echo $?           # errors printed, exit 1; status still idle, homed
  # (c) restore it and change faulted-release-timeout, then:
  kill -HUP $(pidof kiseki-daemon); sleep 3; $C log | tail
  $C status                    # idle, nothing homed
  # (d) $C enable; $C estop; $C reload  (after one more edit)
  $C status                    # faulted, latched; $C recover -> idle
  ```

- **Pass:** (a) answered "unchanged", motors stay energised, still
  homed; (b) the diagnostics printed, `status` unchanged (homed,
  enabled); (c) the event log shows the SIGHUP, the session end and a new
  bring-up; drivers released (shafts turn by hand) and the board back
  `idle` within a few seconds; (d) the new machine comes up `faulted`
  with the stop's reason, everything but `recover`/`reconnect`/`reload`
  refused until `recover`.
- **Output to keep:** daemon stderr, `$C log` after each step.

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** a changed config (`invert-direction`, later the homing speed, the approach bound and the Z travel) applied by `reload`: session ended, motors released, both devices up again, no restart. Not done: unchanged reload, SIGHUP, the latch across a reload.

## 221. machine.abort with a real move (ksk-2j7t) (needs the user)

- **Energised:** X and Y drivers enabled; X and Y home and a long move is
  aborted. No heater, no Z, no E.

- [ ] **Closes:** `machine.abort` ends a running console move on the SKR
  at once (the machine faults, the board halts), latches nothing, and
  `clear-queue` drops what waits behind it.
- **Equipment:** as #197.
- **Do:**

  ```sh
  $C enable; $C home x y; $C gcode G1 X20 Y20 F6000
  $C gcode G1 X200 Y200 F1200 &      # a long slow move
  $C gcode M114 &                    # queued behind it
  sleep 2; $C clear-queue; time $C abort
  $C status                          # faulted; homing lost
  $C recover; $C home x y            # no latch: recover is enough
  ```

- **Pass:** `clear-queue` reports 1 cancelled and the `M114` client gets
  `cancelled`; `abort` answers `abort requested for gcode.run`; the toolhead
  stops within one motion tick of the move's answer (no further steps)
  and stays; `status` is `faulted` with the abort's reason; `recover`
  succeeds without anything else.
- **Output to keep:** the `time` value, `status` after the abort.

## 222. A board renamed through the config: baked id, previous-id error (ksk-i0s8)

- **Energised:** nothing (no motor supply, no heater); the board is flashed.

- [ ] **Closes:** an image built with `cargo build-fw configs/printers/<x>.kdl
  --device <name>` reports the config's `link id=` as its device id (USB
  serial number, `identify`), and the host says, for a board that was not
  re-flashed after the config's `id=` changed, that it is still on its old id
  (`previous-id=`) instead of only "not found". Run on the simulator only so
  far.
- **Equipment:** the SKR on USB, the printer config of the first hardware
  session (`configs/printers/ender3-hwtest.kdl`), a copy of it with a new `id=`
  and `previous-id="jv4d97r6md1r"`, a debug probe or Katapult to flash.
- **Do:**

  ```sh
  cp configs/printers/ender3-hwtest.kdl /tmp/ender3-renamed.kdl
  # edit /tmp/ender3-renamed.kdl: link "usb" id="renamed-skr" previous-id="jv4d97r6md1r"
  # run from the repository top; the copy is outside configs/, so it needs the board directory
  B="--board-dir $PWD/configs/boards"
  cargo build-fw /tmp/ender3-renamed.kdl --device main $B --print # id and its source line
  kiseki-cli --config /tmp/ender3-renamed.kdl $B machine status   # board still has the old image
  cargo build-fw /tmp/ender3-renamed.kdl --device main $B         # build, flash it (README.md)
  ls /dev/serial/by-id/ ; kiseki-cli devices                      # the new id
  kiseki-cli --config /tmp/ender3-renamed.kdl $B machine status   # connects
  ```

- **Pass:** before flashing, the error reads `ERROR: a device with the
  previous id `jv4d97r6md1r` is present, and device `main` is `renamed-skr`
  now: this board has old firmware. Rebuild and flash ...` and nothing connects; after flashing, `devices` lists
  `renamed-skr` and the connect succeeds.
- **Output to keep:** the error text, `ls /dev/serial/by-id/` before and after.

## 223. Build hash with the firmware options: a config's image connects, another refuses (ksk-9973)

- **Energised:** nothing (no motor supply, no heater); the board is flashed twice.

- [ ] **Closes:** the image's build hash folds in the firmware options
  (`docs/firmware-build-proposal.md` section 6): an image built by
  `cargo build-fw` for the config reports the hash the host expects, and an
  image built with other options (a direct `fw/` build with no options) is refused at
  connect with a text that says so; the plain debug CLI (no `--config`) still
  talks to both. Run on the simulator only so far (the two hashes of the
  build artefacts and of the host agree for the Ender 3 and Trident devices).
- **Equipment:** the SKR on USB, `configs/printers/ender3-hwtest.kdl`, a way to flash (README.md).
- **Do:**

  ```sh
  (cd fw && cargo build --release)   # a direct build: no options; flash fw/target/thumbv6m-none-eabi/release/kiseki-fw-stm32
  # flash it, then:
  kiseki-cli devices                                              # lists the device; build hash
  kiseki-cli --config configs/printers/ender3-hwtest.kdl machine status
  cargo build-fw configs/printers/ender3-hwtest.kdl --device main # the config's image
  # flash it, then:
  kiseki-cli devices
  kiseki-cli --config configs/printers/ender3-hwtest.kdl machine status
  ```

- **Pass:** with the direct-build image `devices` and `kiseki-cli` without
  `--config` work, and `machine status` fails with `ERROR: device `main` runs
  firmware that was not built for this config: its image was built with no
  firmware options (...) Rebuild and flash the firmware for this device
  (`cargo build-fw <printer config> --device main`)`; with the config's image
  `machine status` connects.
- **Also:** flash `cargo build-fw configs/printers/ender3-hwtest.kdl --device
  main --features bench-stream` (a bench image of the config): `machine status`
  is refused with both hashes (cargo features are part of the hash); with
  `kiseki-cli --config ... --allow-firmware-mismatch machine status` it prints
  `WARNING: device `main` runs firmware that was NOT built for this config`
  with both hashes and then connects (a bench image holds drivers off).
  The daemon has no such flag.
- **Output to keep:** both error/status outputs, the two build hashes from `devices`, the WARNING line.

## 224. A board not adopted releases a dead host's drivers (ksk-qung) (needs the user)

- **Energised:** every driver of the SKR (X, Y, Z and E: the `machine`
  session's `enable` enables them all; it cannot enable one alone), holding,
  never moved, with the motor supply on; no heater. Needs the user present
  because drivers are enabled. **Z drops** when its driver releases (belted
  Z, see "Z session rule" above), which this test makes happen on purpose:
  before `enable`, rest the carriage on the bed or on a block (nothing
  between nozzle and bed that it can hit), and keep it resting there for
  the whole test. The part without a driver (identify only) cannot show the
  release, so there is none.

- [ ] **Closes:** (a) identify and describe do not restart the device's
  host-loss timer (`docs/protocol.md` "Host-loss watchdog"): a host that
  only identifies the board (a bring-up refusing it in pass 1 and retrying,
  an identify poll) does not keep a dead host's drivers enabled; (b) a
  bring-up that fails after pass 1 releases the boards it started at once.
  Run on the simulator only so far (`crates/kiseki-host/tests/refused_board.rs`:
  released 5.0 s after the last session message, heater off at 2 s;
  `crates/kiseki-machine/tests/failed_bringup.rs`: released by the end of
  the first failed attempt).
- **Equipment:** the SKR on USB with the image of this change
  (`cargo build-fw configs/printers/ender3-hwtest.kdl --device main`),
  `configs/printers/ender3-hwtest.kdl`, and two copies of it, never
  committed: `/tmp/wrong-id.kdl` with `id=` on the device's link changed to
  another valid id (refused with `IdMismatch` after identify only), and
  `/tmp/too-fast.kdl` with the kinematics `max-velocity` raised from 50 to
  5000 mm/s (loads as a config: `kiseki-cli --config /tmp/too-fast.kdl --board-dir configs/boards
  config` prints it; the SKR's 80 usteps/mm at 5000 mm/s is 400 k steps/s,
  above the image's step limit of about 120 k, so the bring-up is refused
  with `StepRate`, a check made after pass 2 has started the board: clock
  exchange, fault clear, endstop input set-up and position reads).
  The copies live outside `configs/`, so every command on them carries
  `--board-dir configs/boards`. Check that the config loads before the run; an unknown input name or a
  bad pin is a config error that sends nothing and would not test (b).
- **Do** (carriage resting on the bed or a block throughout):

  ```sh
  # (a) refused in pass 1
  kiseki-cli --config configs/printers/ender3-hwtest.kdl machine
  #   > enable       (X, Y, Z and E hold)
  # from another terminal: kill -KILL the kiseki-cli process (no shutdown)
  for i in $(seq 30); do kiseki-cli --config /tmp/wrong-id.kdl --board-dir configs/boards machine status; sleep 2; done
  # (a second variant: `while true; do kiseki-cli identify; sleep 0.2; done`)
  kiseki-cli --config configs/printers/ender3-hwtest.kdl machine status
  # (b) refused after pass 1 (start the second command at once after the kill)
  kiseki-cli --config configs/printers/ender3-hwtest.kdl machine
  #   > enable
  # from another terminal: kill -KILL the kiseki-cli process
  # (note the time of the kill: the shaft holds)
  kiseki-cli --config /tmp/too-fast.kdl --board-dir configs/boards machine status
  ```

- **Pass:** (a) every refusing run prints the `IdMismatch` error; the X
  shaft turns freely (and Z settles onto its support) about 5 s after the
  kill although the refusals continue (by hand, or the TMC's enable LED
  where visible); the last command connects and reports `HostLost` held
  from a previous session, cleared (not a lock-out). (b) the run prints the
  `StepRate` error within about 1 s of the kill, and the drivers release
  as it exits: the X shaft turns freely (and Z settles) within 1 s of the
  error, at most about 3 s after the kill, that is before the 5 s timeout
  that would release them anyway. Fail: holding torque still there 3.5 s
  after the kill in (b) (only the timeout, at 5 s, then frees it), or 10 s
  after the kill in (a).
- **Output to keep:** time of the kill, of the error print and of the release (stopwatch), the
  outputs of the refusing runs and of the last command.

## 225. Daemon killed mid-print, restarted: `interrupted`, nothing resumed; upload and delete (ksk-12l3) (needs the user)

**Image:** the config's image, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` (Common setup).

- **Energised:** X and Y drivers enabled and homed; a short air print
  with no heater switched and no extrusion (`G1 X Y` moves only, from a
  file made for the purpose). No Z, no E.

- [ ] **Closes:** slice 3a against a real device: an upload over the TCP
  port lands in the G-code directory; a job started from it, with the
  daemon then killed (`kill -9`) mid-job and started again, is reported
  as the last job `interrupted` (line and layer) with a warning event; the
  board, which lost its host, comes up as after any start (motors
  released: shafts turn by hand; `HostLost` a warning only), and nothing
  moves until asked; the running job's file cannot be replaced or deleted
  while the job runs. Run on the simulator and with real sockets only so
  far (`crates/kiseki-daemon/tests/files.rs`, `tests/upload.rs`).
- **Equipment:** as #197 (`$C` is `kiseki-cli --daemon`); a G-code file of
  XY moves inside the bed lasting a minute (`air.gcode`, `G28 X Y` not in
  it).
- **Do:**

  ```sh
  $C upload air.gcode; $C files
  $C enable; $C home x y
  $C print air.gcode --no-wait
  $C upload air.gcode; $C delete air.gcode     # both refused while it runs
  kill -9 $(pidof kiseki-daemon)               # mid-job
  # start the daemon again as before, then:
  $C status; $C log | tail
  $C delete air.gcode; $C files
  ```

- **Pass:** the upload prints `uploaded air.gcode`; during the job both
  the upload and the delete are refused with `state: ... running job`;
  motion stops within the board's host-loss timeout after the kill; after
  the restart `status` shows the last job `interrupted` with a line and
  layer, the log has the `interrupted ... not resumed` warning, the
  machine is `configured` (motors released) and idle; the delete then
  succeeds.
- **Output to keep:** daemon stderr of both runs, `$C status` and
  `$C log` after the restart, `<data>/job.json`.

## 226. Console lines during a print: fan at once, refusals (ksk-12l3) (needs the user)

**Image:** the config's image, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` (Common setup).

- **Energised:** X and Y drivers enabled and homed; the air print of #224
  (XY moves only, no heater switched, no extrusion); FAN0 (`part`) switched
  from the console. No Z, no E, no heater.

- [ ] **Closes:** slice 3b against a real device: during a running job a
  console `M106` changes the part fan at once (well before the ~2 s of
  queued motion has run), `M114` answers, a move and `G28` are refused
  with nothing moving off the job's path; while paused the toolhead stays
  put through console lines and the job resumes on its path; a cancel
  with lines sent just before answers them. Run on the simulator only so
  far (`crates/kiseki-gcode/tests/job_console.rs`,
  `crates/kiseki-daemon/tests/daemon.rs` `console_lines_during_a_print`).
- **Equipment:** as #224 (`$C` is `kiseki-cli --daemon`, `air.gcode`).
- **Do:**

  ```sh
  $C enable; $C home x y
  $C print air.gcode --no-wait
  $C gcode "M106 S255"; $C status      # fan audibly on at once
  $C gcode "M114"; $C gcode "G1 X10"; $C gcode "G28"   # position; both refused
  $C gcode "M107"
  $C pause; $C gcode "M114"; $C gcode "G1 X10"          # refused; toolhead still
  $C resume
  $C cancel
  ```

- **Pass:** the fan starts and stops within about a second of each line
  (by ear) while the toolhead keeps moving; `G1` and `G28` print
  `refused: ... not allowed from the console while a job prints or is
  paused`; paused, the toolhead does not move and resumes on its path;
  the job ends `cancelled`, fans off.
- **Output to keep:** daemon stderr, `$C log` after the cancel.

## 227. One owner per board (ksk-67fo)

- **Energised:** nothing: drivers off is enough (no `enable`, no heater);
  the test only checks who may talk to the board.
- [ ] **Closes:** device ownership on a real USB tty (run on the simulator
  over ptys only: `crates/kiseki-daemon/tests/ownership.rs`): a second
  program is refused before it sends anything, the lock follows the
  by-id name and `/dev/ttyACM*` alike, and it is gone after `kill -9`;
  the tty's `TIOCEXCL` clears on the owner's last close (a pty held open
  by the simulator never clears it).
- **Equipment:** the SKR on USB with its normal image
  (`cargo build-fw configs/printers/ender3-hwtest.kdl --device main`),
  `configs/printers/ender3-hwtest.kdl`.
- **Do:**

  ```sh
  target/release/kiseki-daemon --config configs/printers/ender3-hwtest.kdl &   # idle
  kiseki-cli --config configs/printers/ender3-hwtest.kdl machine status       # refused
  kiseki-cli --serial /dev/ttyACM0 identify                                   # refused (other name)
  kiseki-cli --serial /dev/serial/by-id/usb-Kiseki_* identify                 # refused
  target/release/kiseki-daemon --config configs/printers/ender3-hwtest.kdl --socket /tmp/b.sock --no-listen &
  kiseki-cli --daemon /tmp/b.sock status                                      # no-device, owner named
  kiseki-cli --daemon reconnect                                               # first daemon: idle again; b still no-device
  kill -KILL <pid of the first daemon>
  kiseki-cli --daemon /tmp/b.sock status                                      # idle within ~2 s
  kill -TERM <pid of b>; kiseki-cli --serial /dev/ttyACM0 identify            # answers
  ```

  Then, with one daemon owning the board again (`kiseki-daemon --config
  ... &`, idle), the identity steps (drivers off throughout):

  ```sh
  # Unplug and replug while owned: the daemon goes no-device, then idle.
  # Between the replug and the daemon's next retry (up to 2 s), by path:
  kiseki-cli --serial /dev/ttyACM0 identify      # refused, names the daemon
  # (also if the board came back as ttyACM1: try that name)
  # Absent board, then plug it in while a plain CLI polls the path:
  #   unplug; in a second shell:
  while ! kiseki-cli --serial /dev/ttyACM0 identify; do sleep 0.2; done
  #   plug the board in: every attempt is refused (`USB device `<id>` ...
  #   is in use ... kiseki-daemon`) until you stop the loop; the daemon
  #   comes up idle and its log shows no session error (identity locks
  #   are taken before node locks, so a refused poll never holds the
  #   node the daemon's retry needs; a poll that lands exactly while the
  #   board enumerates may instead say "changed while it was being
  #   opened": also a refusal, nothing sent).
  # A board reset by its button during an interactive session:
  kill -TERM <daemon>; kiseki-cli --config configs/printers/ender3-hwtest.kdl machine
  #   in another shell, after pressing reset: kiseki-cli --serial /dev/ttyACM0 identify -> refused (kiseki-cli)
  ```

- **Expected:** each refusal prints `... is in use by another Kiseki
  process (pid N, kiseki-daemon); stop that process ...` and the first
  daemon's log shows no session error (both run as the same non-root
  user); `ls $XDG_RUNTIME_DIR/kiseki` lists
  `dev-166-*.lock` and `usb-*.lock`. While the board is unplugged or
  between replug and retry no `kiseki-cli` reaches it under any name (the
  firmware's link statistics, if read later, show no stray Identify), and
  `dev-166-*` of a node the board no longer has is not locked (`flock -n
  $XDG_RUNTIME_DIR/kiseki/dev-166-0.lock true` succeeds after the board moved to
  `ttyACM1`). In its bootloader (double reset) the board has no Kiseki
  identity: there only the port's node lock applies (not a failure).
  Not testable without hardware: the sysfs record of a real
  CDC-ACM tty at the instant it appears (the unit test reads this
  machine's sysfs for plugged boards; the ownership tests use ptys behind
  a fake by-id directory).

## 228. Reads never keep a dead host's drivers; a session's lifeline does (ksk-ah7s) (needs the user)

- **Energised:** every driver of the SKR (X, Y, Z and E, enabled by the
  `machine` session's `enable`), holding, never moved, motor supply on; no
  heater. Needs the user present because drivers are enabled. **Z drops**
  when its driver releases (belted Z, "Z session rule" above), which part
  (a) makes happen on purpose: before `enable`, rest the carriage on the
  bed or on a block (nothing between nozzle and bed that it can hit), and
  keep it resting there for the whole test. As in #224, nothing in this
  test moves X, Y or Z: the carriage stays supported throughout (part (c)
  turns only the extruder gear, filament unloaded).

- [ ] **Closes:** the host liveness table (`docs/protocol.md` "Host
  liveness"): (a) a tool polling reads (clock, position, driver status,
  info) does not keep a dead host's drivers enabled; (b) an idle `machine`
  session at its prompt keeps them enabled indefinitely through its
  lifeline (`kiseki/host/alive` every 100 ms), at the shortest timeout
  too, with NOTHING else sending counting traffic (the config of (b) has
  no heater, fan or LED: their periodic `heater/set` and `fan/set` count
  as host traffic on their own and would keep the board alive whether or
  not the lifeline works, so a config with them proves nothing about it);
  (c) `move ... --poll-driver` longer than the timeout is not cut off.
  Run on the simulator only so far (`crates/kiseki-host/tests/refused_board.rs`
  `a_debug_tool_polling_every_read_does_not_keep_outputs_on`: released at
  5.0 s; `crates/kiseki-machine/tests/liveness.rs`: 10 minutes held at 1 s
  on bare configs, with the longest gap between counting messages measured
  on the device: the send interval is at most 250 ms; the device-side gap
  measured on the simulator was up to 260 ms while Faulted and 296 ms on a
  device outside a homing move, so a 1 s timeout there tolerates one lost
  lifeline, not two).
- **Equipment:** the SKR on USB with the image of this change
  (`cargo build-fw configs/printers/ender3-hwtest.kdl --device main`; the
  schema hash changed, an older image is refused),
  a copy of `configs/printers/ender3-hwtest.kdl`, never committed,
  `/tmp/ender3-bare-1s.kdl`, with `host-loss-timeout 1` added to the device
  block (the shortest timeout) and every `temperature-sensor` and `fan`
  node deleted (no heater, fan or LED is then commanded; `kiseki-cli
  --config /tmp/ender3-bare-1s.kdl --board-dir configs/boards config`
  shows "host-loss timeout 1 s" and no fans), a stopwatch; `$DEV` the
  board's `/dev/serial/by-id/...` path; the extruder's **filament fully
  unloaded** for (c) (the gear turns, nothing is pushed).
- **Do** (carriage resting on the bed or a block throughout; no X, Y or Z
  move anywhere in this test):

  ```sh
  # (b) idle session holds at the shortest timeout, bare config
  kiseki-cli --config /tmp/ender3-bare-1s.kdl --board-dir configs/boards machine
  #   > enable       (X, Y, Z and E hold); wait 4 minutes at the prompt
  # (a) kill the session, then poll reads only
  # from another terminal: kill -KILL the kiseki-cli process; note the time
  while true; do kiseki-cli --serial $DEV clock; kiseki-cli --serial $DEV \
    driver status 0; kiseki-cli --serial $DEV identify; done
  #   stop the loop after 30 s
  kiseki-cli --serial $DEV clear-fault
  # (c) the extruder gear turns for 10 s with driver polling (motor 3 = E,
  # filament unloaded; X, Y and Z do not move)
  kiseki-cli --serial $DEV move 3 800 10 --poll-driver 3
  ```

- **Pass:** (b) holding torque on every shaft for the whole 4 minutes
  (and no `HostLost` reported when the session ends normally). (a) the X
  shaft turns freely (and Z settles onto its support) about 1 s after the
  kill (the timeout set in (b)) although the read loop keeps running;
  `clear-fault` reports `HostLost`. (c) the move completes ("motor 3
  moved; N driver status reads ... ok"), no `HostLost`. Fail: torque still
  there 5 s after the kill in (a), or a release during (b) or (c).
  If (b) is run with the unmodified `ender3-hwtest.kdl` it does NOT test
  the lifeline (the fans' commands keep the board alive): only the bare
  copy counts.
- **Output to keep:** time of the kill and of the release (stopwatch), the
  loop's output, the `clear-fault` and `move` outputs.

## 229. First flash through the tool: probe-rs, identity check, drivers off (ksk-nku4) (needs the user)

- **Energised:** only the board's logic (USB) and, during the write, the
  probe; motor supply may be on but no driver is enabled and no heater is
  configured. The user is present for the whole test. The board resets
  during the test: **a held Z drops on reset** (the belted Z of this Ender,
  "Z session rule" above), so before starting rest the carriage on the bed
  or on a block and keep it supported throughout. Before the test: no
  daemon or `kiseki-cli` session running, every driver off (the board
  freshly powered, or `kiseki-cli --config ... machine status` shows none
  enabled).
- [ ] **Closes:** `cargo build-fw ... --flash` (flash slice 1) on a real
  board and a real J-Link (run on the simulator over ptys with a fake
  `probe-rs` only: `crates/kiseki-flash/tests/pty.rs`): `probe-rs list`
  output parsed for the attached J-Link (probe-rs 0.31), the UID read
  through the probe (`probe-rs read ... b32 0x1fff7590 3`: does probe-rs
  read the G0B1's system memory, and does the core keep running through
  it) equal to the UID the board reports, the probe named in full on every
  call, `download --verify` keeps Katapult at `0x0800_0000`, `reset` starts
  the new image, the board re-enumerates under its id on the same USB path
  within 10 s and reports the build hash just built.
- **Equipment:** the SKR on USB in the Ender 3, the J-Link on its SWD
  header (the only probe attached), `configs/printers/ender3-hwtest.kdl`,
  the image of this change on the board already (the schema changed: an
  older image is "another schema", whose identity cannot be checked; flash
  it once by hand per `fw/README.md`, or accept the IDENTITY NOT CHECKED
  question in step 2 and repeat step 2). Since ksk-z91r (2026-12-02)
  `uid_hash` is fasthash64 of the UID (schema semantic revision 1): an
  image from before that is "another schema" in the same way.
- **Do:**

  ```sh
  cargo build-fw configs/printers/ender3-hwtest.kdl --device main \
      --flash --flash-method probe-rs --print          # the plan; touches nothing
  cargo build-fw configs/printers/ender3-hwtest.kdl --device main \
      --flash --flash-method probe-rs                  # answer y to "Flash main through probe ...?"
  kiseki-cli --config configs/printers/ender3-hwtest.kdl machine status
  # Then once more with no probe attached (unplug the J-Link):
  cargo build-fw configs/printers/ender3-hwtest.kdl --device main --flash --flash-method probe-rs
  ```

- **Expected:** `--print` shows the plan with the `probe-rs read ... b32
  0x1fff7590 3` identity line and exits without touching anything (no
  `probe-rs` process runs). The flash run prints `main: \`<id>\` on
  /dev/serial/by-id/... (USB 1-...), build hash 0x...`, `running: probe-rs
  read --chip STM32G0B1RE --probe 1366:0101:<serial> --non-interactive b32
  0x1fff7590 3`, `about to write and reset through debug probe
  1366:0101:<serial> (...), chip STM32G0B1RE`, `board checked: main ...`,
  `identity: the chip behind the probe has the unique ID main reported`,
  the question, the two `running: probe-rs ...` lines (each with `--probe
  1366:0101:<serial> --non-interactive`) with probe-rs's own progress, then
  `flashed main: <elf> build hash 0x..., came back as <id>` (exit 0);
  `machine status` brings the board up (build hash accepted). If the read
  is refused by probe-rs (its help says it reads RAM only), the run says
  `IDENTITY NOT CHECKED (`probe-rs read` of the UID failed ...)` and asks:
  record that and answer n (then the identity check needs another read
  method: bean). With the J-Link unplugged: `no debug probe found
  (`probe-rs list`) ... Nothing was touched`, exit 2, the board still
  answers. Record the run's duration, probe-rs's `list` line and the
  `read` output in ksk-nku4. Not testable without hardware: the real
  `probe-rs list` format, `read` of the UID and whether it halts the core,
  `--verify` against the G0B1, how long re-enumeration takes after
  `probe-rs reset`.
  Optional, and only if the user wants it (risky: it may leave the board
  with a partial image until it is flashed again; never a routine test):
  press Ctrl-C once during `probe-rs download`. Expected: `SIGINT:
  interrupt held until probe-rs download ends`, the write finishes, then
  `flash interrupted ... NOT reset`, exit 1; then run the flash again and
  expect a normal success. Pressing Ctrl-C twice cuts the write (partial
  image); recovery is the same rerun. The interrupt handling itself is
  tested on ptys with a fake probe-rs (`crates/kiseki-flash/tests/pty.rs`).

## 230. Flash refused while a driver holds; a dead host's driver releases (ksk-nku4) (needs the user)

- **Energised:** motor X's driver (enabled and holding, carriage at rest
  mid-travel; X is belted and does not fall). Z and E stay off; no heater
  is configured. The user is present for the whole test: step 4 releases X
  on purpose and resets the board. **A held Z drops on reset**: Z is never
  enabled here, but rest the carriage on the bed or a block anyway and keep
  it supported throughout.
- [ ] **Closes:** the board-state check on hardware: `GetPosition.enabled`
  read through the tool, the refusal before anything is reset, the tool's
  reads not restarting the host-loss timer (X releases at the timeout
  although the tool is run again and again), and `--force-release`
  proceeding after the warning (simulator only:
  `energised_board_refused_then_forced` in `crates/kiseki-flash/tests/pty.rs`,
  `crates/kiseki-flash/tests/dead_host.rs`).
- **Equipment:** as 229, after it passed; a stopwatch.
- **Do:**

  ```sh
  cargo build-fw configs/printers/ender3-hwtest.kdl --device main \
      --flash --flash-method probe-rs --print          # the plan; touches nothing
  kiseki-cli --config configs/printers/ender3-hwtest.kdl machine
  #   > enable x ; then kill -KILL the kiseki-cli process from another
  #   terminal (a dead host); start the stopwatch
  # at once, and again every 2 s until 10 s after the kill:
  cargo build-fw configs/printers/ender3-hwtest.kdl --device main --flash --flash-method probe-rs
  # then, after a new `machine` session enabled X and quit normally (the
  # session's lifeline ends; X holds until the board's host-loss timeout):
  cargo build-fw configs/printers/ender3-hwtest.kdl --device main --flash --flash-method probe-rs --force-release
  ```

- **Expected:** `--print` touches nothing. The repeated runs exit 2 with
  `main: motor 0 is enabled and holding; resetting releases it ... Release
  the drivers first ... this tool's reads do not count ... Nothing was
  touched` and `probe-rs` never runs, until X releases: the X shaft turns
  freely about 5 s after the kill (the default host-loss timeout) although
  the runs continue; afterwards a run proceeds to `probe-rs list` and the
  identity check (answer n at the question). Fail: X still holding 7 s
  after the kill. The `--force-release` run (if X still holds; otherwise
  repeat it within the timeout of a fresh `enable x`) prints `main: motor 0
  is enabled and holding`, the `WARNING: flashing resets main ... Z axis
  DROPS ...` text, the identity line, asks, flashes after y, X releases at
  the reset, and the run ends with `flashed main: ...`.

## 231. First flash through Katapult over USB, drivers off (ksk-ymwh) (needs the user)

- **Energised:** only the board's logic (USB); motor supply may be on but
  no driver is enabled and no heater is configured or on. The user is
  present for the whole test. The board resets twice (into Katapult, then
  into the new image): **a held Z drops on reset** (the belted Z of this
  Ender, "Z session rule" above), so before starting rest the carriage on
  the bed or on a block and keep it supported throughout. Before the test:
  no daemon or `kiseki-cli` session running, every driver off (freshly
  powered, or `kiseki-cli --config ... machine status` shows none enabled).
  The J-Link stays attached as the way back (test 229's command) but is
  not used.
- [ ] **Closes:** `cargo build-fw ... --flash` with the `katapult` method
  (flash slice 2; run on the simulator and over ptys only:
  `crates/kiseki-flash/src/tests_katapult.rs`, `tests/katapult_pty.rs`) on
  the real SKR with its real Katapult, and with it every interface fact in
  `docs/katapult-interface.md` "What the flash client relies on": the CRC
  (any accepted frame confirms it), CONNECT's layout and MCU string, the
  block size, SEND_BLOCK/REQUEST_BLOCK reply layouts (the read-back
  compares every block), page-wise erase (the old image's tail beyond the
  new image is not wiped: not visible from the tool, see the optional step),
  the USB id Katapult enumerates with, the time it takes to appear on the
  same USB port path, the new image starting after COMPLETE.
- **Equipment:** the SKR on USB in the Ender 3 with Katapult at
  `0x0800_0000` (application at `0x0800_2000`), `configs/printers/ender3-hwtest.kdl`,
  a Kiseki image of this schema on the board (else the run uses the
  1200-baud touch and asks about the unknown state: answer only after
  checking the drivers are off).
- **Do:**

  ```sh
  cargo build-fw configs/printers/ender3-hwtest.kdl --device main --flash --print   # the plan; touches nothing
  ls -l /dev/serial/by-id/; lsusb                                                   # before
  cargo build-fw configs/printers/ender3-hwtest.kdl --device main --flash           # answer y
  kiseki-cli --config configs/printers/ender3-hwtest.kdl machine status
  ```

- **Expected:** `--print` says `method katapult (bootloader katapult, USB
  link)`, the image `from 0x08002000`, the `match ... SAME USB port path`
  line, and touches nothing. The run prints `main: \`<id>\` on ... (USB
  1-...)`, `about to reset main ... into Katapult`, the question, `entering
  Katapult` (or `no reply to the bootloader request ... waiting`),
  `Katapult appeared on USB 1-...: /dev/ttyACM...` within a few seconds
  (record the time and `lsusb`'s id: expected `1d50:6177`), `Katapult on
  ...: MCU \`...\`, application at 0x08002000, block 64 bytes, version
  \`...\`` (record the MCU string and block size exactly: the MCU check is
  a guess until now), then `read-back check before writing: blocks at
  0x08002000 and 0x... read as assumed; the first holds a vector table
  (stack 0x200..., reset 0x0800...)` (record the line: a vector table of
  the old image shows that REQUEST_BLOCK reads the flash, open question 4;
  `neither erased nor a vector table` with an image on the board means it
  reads something else: report it; the flash still proceeds and the
  come-back check decides), `writing N bytes (...)`, `written and read
  back ... (0 resends, 0 NACKs)`, then `flashed main: <elf> build hash
  0x..., came back as <id>`, exit 0, in total about 5 to 15 s (record it).
  The come-back line (the new build hash reported by the board) is what
  proves the write; the read-back is an early diagnostic.
  `machine status` brings the board up.
  Failures and what they mean (each message names the assumption that
  failed, `docs/katapult-interface.md` "Assumptions not yet confirmed"):
  - CONNECT refused (MCU string, application start, block size) or the
    read-back check refused (`refused before writing`, REQUEST_BLOCK's
    reply layout): COMPLETE was sent and nothing was written; the board
    should be back on its old image (if not, power-cycle). Record the
    message, change nothing, report.
  - `flash failed at the first block ... SEND_BLOCK ... does not hold`:
    SEND_BLOCK's reply layout is not the assumed one. The first page is
    erased: the board has **no runnable application** and waits in
    Katapult; the bootloader is intact. Rerunning with `--port` fails the
    same way. Recover with the J-Link: test 229's command (drivers off,
    i.e. `cargo build-fw ... --flash --flash-method probe-rs
    --dead-board`), then report the message.
  - Anything else after the first block: the message names the Katapult
    node: rerun with `--port <node>`; if that fails the same way, the
    J-Link as above.
  Optional, user's choice (risky only in that the image is partial until
  flashed again): press Ctrl-C during `writing ...`. Expected: `SIGINT:
  stopping after the current Katapult block`, exit 3, `flash interrupted
  at block K of N ... PARTIAL image ... --port <node>`; then rerun with
  `--port <node>` (the board still waits in Katapult) and expect success.
  Optional, only with the user's consent and by the bench agent (a J-Link
  read halts nothing but touches the target): after the flash, read the
  first and the last block of the application with `probe-rs read` and
  compare them with the image: equal confirms independently of
  REQUEST_BLOCK that the write took (open question 4).

**Result 2026-12-02, second part (hardware session, Eddy USB on its own USB cable, not mounted, lying on the bench; SKR in the Ender 3 as `main`; `configs/printers/ender3-eddy-usb-hwtest.kdl`, branch eddy-usb-hw1):** not run as written, but the first Katapult flash of the SKR on hardware happened here: `cargo build-fw configs/printers/ender3-eddy-usb-hwtest.kdl --device main --flash`, the old image on another schema. Without a terminal: refused, state unknown, nothing touched (exit 2). With `--accept-unknown-state`: the 1200-baud touch was reported as FAILED (`Broken pipe`, `Nothing was reset`, exit 2) although the board had entered Katapult (1d50:6177 on the same port 7-1.4): bean ksk-pkgs. Then `--port <the Katapult node> --yes`: written, verified, came back as `jv4d97r6md1r` with build hash 792dbebae1725e3b, exit 0, 5.9 s (132312 bytes). Fixed since (ksk-pkgs, fake environment only): the error of a DTR request after the port is open is reported and the flash goes on to the wait for Katapult. Hardware re-check owed: this command against an SKR image on another schema, expecting one run, exit 0.

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** the first run reset the SKR into Katapult and then failed: `/dev/ttyACM1: Permission denied` (the node was accessible a moment later: opened before udev had applied the access rule; as ksk-18st on the RP2040). The old image was intact. A second run with `--port /dev/ttyACM1 --yes` wrote and verified the image; the board came back as `jv4d97r6md1r` with build hash `f93ed334fd2d9727`. That run's output showed no result line after the identity warning (not investigated). Drivers off throughout. Not done: the refusals, an interrupted flash.

## 232. Katapult flash: refusals and a board already in Katapult (ksk-ymwh) (needs the user)

- **Energised:** as 231 (logic only; the X driver enabled in step 1, so the
  user is present and the carriage supported).
- [ ] **Closes:** on hardware, the refusals before the reset and the
  explicit `--port` path for a waiting Katapult (simulator and ptys only so
  far): an enabled driver refuses with nothing reset; a Katapult reached by
  double reset is written only when `--port` names it.
- **Do:**

  ```sh
  kiseki-cli --config configs/printers/ender3-hwtest.kdl machine   # enable x, then quit (X holds)
  cargo build-fw configs/printers/ender3-hwtest.kdl --device main --flash   # expect the refusal
  # power-cycle, then double-press reset within 0.5 s: Katapult waits
  cargo build-fw configs/printers/ender3-hwtest.kdl --device main --flash   # expect: not found, refused
  cargo build-fw configs/printers/ender3-hwtest.kdl --device main --flash --port /dev/serial/by-path/<katapult node>
  ```

- **Expected:** step 1 `motor 0 is enabled and holding ... Nothing was
  touched`, exit 2, X still holds. Unverified: once no host talks to the
  board its host-loss timer may release the drivers before the flash runs
  (then the flash is not refused for X: check that X still holds right
  before the flash command, and report what happened either way; if X has
  been released and the tool then asks whether to flash, answer "n": the
  refusal is what this step tests, and the step is repeated with X
  enabled right before the command). With Katapult waiting and no `--port`:
  `no Kiseki USB device with id ...`, exit 2, nothing sent. With `--port`
  naming it: `... is a Katapult bootloader on USB 1-... It is written
  with main's image because --port names it. IDENTITY NOT CHECKED: which
  board this is can NOT be checked, only its chip family (STM32G0B1RE) and
  application start, after CONNECT`, then the identity question (answer
  y; with `--yes` added it is not asked: the shared rule, user decision
  2026-12-02), then as 231, exit 0.

## 233. First flash of a blank Eddy USB from BOOTSEL through the tool (ksk-gfgx) (needs the user)

Note (ksk-m73k): a plain `cargo build-fw btt-eddy-usb --board` image now
carries the board file's probe at 400 kHz with the internal pull-ups off
(before: 100 kHz / internal, the RP2040 default). Its build hash equals the
no-option image's (ksk-ekpa), so the come-back hash check of 233 to 235
does not show which of the two runs.

- **Energised:** nothing: the Eddy USB has no motors or heaters; only its
  USB cable to the host.
- [ ] **Closes:** on hardware, flash slice 3's first flash from BOOTSEL
  (simulator and fakes only so far): PICOBOOT on a real RP2040 (commands,
  zero-length acknowledgements, status reply), the boot device found by
  its USB port path, the udev rule, erase/write/read timing, REBOOT
  starting the image, the come-back check.
- **Do** (the user plugs the board; before step 3 the udev rule
  `docs/user/examples/60-kiseki-rp2040.rules` is NOT yet installed):

  ```sh
  cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"' --flash --print   # 1: the plan, touches nothing
  # 2: hold BOOT while plugging the Eddy USB in
  grep -l 2e8a /sys/bus/usb/devices/*/idVendor                          # its port path, e.g. 1-1.3
  cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"' --flash           # 3: expect refused: not named
  cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"' --flash --usb-path <port>   # 4: no rule: answer y to the identity question; expect the rule printed
  # 5: install the rule (sudo cp ..., udevadm reload + trigger), replug with BOOT held
  sudo dmesg -C; (dmesg -w > /tmp/eddy-dmesg.txt &)                     # 6a: kernel log of the whole run (stop it afterwards: kill %1)
  time cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"' --flash --usb-path <port>   # 6: answer y to the identity question
  ```

  The identity question is the shared "identity not checked" rule (user
  decision 2026-12-02): a board named by `--usb-path` cannot be asked who
  it is. Without `--yes` a terminal asks; with `--usb-path` and `--yes` it
  writes without a question, terminal or not (the notice still says
  IDENTITY NOT CHECKED); in 6 try once with the output piped and without
  `--yes` (`... --usb-path <port> < /dev/null | cat`, no terminal): refused
  before anything is touched.

- **Expected:** 1 prints `method        rp2040-rom` and the plan; 3: `no
  Kiseki USB device with id eddy`, exit 2, nothing opened; 4: `cannot be
  opened by this user` with the rule, exit 3, nothing written; 6: `USB
  <port> is an RP2040 in its ROM bootloader ... written because
  --usb-path names it`, the write and read-back of about 410 pages in 26
  sectors, `rebooting into the application`, then `flashed ... came back
  as eddy`, exit 0. Record the time of step 6 (estimate: under 5 s for the
  write). Then #210's checks. 4 and 6 first print `IDENTITY NOT CHECKED:
  only the USB id 2e8a:0003 and the port path <port> was verified ... will be
  ERASED` and ask.
- **Facts taken from documents this confirms:** the boot device's ids
  `2e8a:0003` (datasheet table 173); the PICOBOOT interface found by class
  0xff/0/0 and two bulk endpoints (tables 174, 2.8.5.3); the command layout
  and the empty acknowledgement in the opposite direction (table 175 and
  the text after it); EXCLUSIVE_ACCESS, EXIT_XIP, FLASH_ERASE, WRITE, READ,
  REBOOT with `pc` 0 (tables 176-181); that nusb can claim the PICOBOOT
  interface while the kernel's mass-storage driver holds the other one.

- **Record (observations the code's choices rest on):**
  - **`dmesg` and EXCLUSIVE mode 1** (the review's request; the code asks
    for mode 1, mass-storage writes refused, the drive stays mounted): in
    the log of step 6 note whether the kernel reports write-protect or I/O
    errors on the `sd` device, a surprise removal, or nothing; whether the
    `RPI-RP2` drive, if it was mounted, stayed mounted during the write; and
    what the log shows at the REBOOT (the device disconnecting). Expected:
    at most write-protect errors on the drive's own writes (none are made),
    no removal until the reboot.
  - **`GET_COMMAND_STATUS` as built:** the code sends `0xC1 0x42`,
    `wValue` 0, `wIndex` the interface, `wLength` **16** and reads a 16-byte
    reply (table 187). Table 186 (datasheet p. 150) prints `wLength` 0000h
    for the same request, but a control read with `wLength` 0 has no data
    stage and cannot return the 16 bytes table 187 describes; the code
    reads 16 and treats table 186's 0 as a misprint (re-read for the fix
    round: the doubt is about the table, not the code). The tool never
    provokes a refusal, so a normal run does not exercise it. Confirm it
    from a capture: `sudo modprobe usbmon`, then `sudo cat
    /sys/kernel/debug/usb/usbmon/<bus>u > /tmp/eddy-usbmon.txt` during 6;
    the control transfers in it (INTERFACE_RESET `41 41`, and GET_COMMAND_STATUS
    `c1 42` only if the ROM ever stalls) show the request as sent. If a run
    ever fails with `status unreadable` in a refusal message, this is the
    suspect: report the capture. Until then the request is UNCONFIRMED.

**Result 2026-12-02 (hardware session, BTT Eddy USB alone on USB port 7-1.2, main 7c382460, default image, build hash e87deff6430b32ec):** run by the agent without a terminal, so `--yes` stood in for the answer; the board was already in BOOTSEL with its drive mounted at `/media/sda1`. 1: plan with `method        rp2040-rom`, exit 0. 3: `no Kiseki USB device with id eddy (found: jv4d97r6md1r)`, exit 2. No terminal and no `--yes`: `the identity is not checked and there is no terminal to ask`, exit 2, nothing touched. 4 (no rule, `--usb-path 7-1.2 --yes`): the IDENTITY NOT CHECKED notice, then `cannot be opened by this user` with the rule, exit 3, nothing written. 5: the rule file installed as shipped; `udevadm trigger` gave the access without a replug (the `uaccess` ACL for the user, who has a seat session; the agent's own session is remote). 6: `writing 408 pages (26 sectors ...)`, `written and every page read back equal; rebooting into the application`, `flashed ... came back as eddy`, exit 0; 1.6 s for the whole command with the image already built. PASSED. `dmesg` of step 6: nothing during the write (no write-protect or I/O error, no removal); at the REBOOT `USB disconnect`, `FAT-fs (sda1): unable to read boot sector to mark fs as dirty`, then the new device 1209:0001 `Kiseki device` serial `eddy`, `ttyACM1`; the mount was gone afterwards. usbmon of step 6 (bus 7): only bulk transfers on the PICOBOOT endpoints (OUT 3, IN 4; the empty acknowledgements in the opposite direction as the code expects), no control transfer: neither INTERFACE_RESET nor GET_COMMAND_STATUS was sent, so the `wLength` 16 request stays UNCONFIRMED. Not done: the interactive question at a terminal.

## 234. Re-flash a running Eddy USB through its reboot request (ksk-gfgx) (needs the user)

- **Energised:** nothing (as 233).
- [ ] **Closes:** on hardware, the re-flash path: the firmware's
  `RomUsb` reboot request, the boot device appearing on the SAME port path,
  the come-back check with the new build hash; an interrupt between
  sectors and the recovery by `--usb-path`.
- **Do** (after 233; the rule installed):

  ```sh
  cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"' --config-node 'firmware { watchdog #false; }' --flash --print
  cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"' --config-node 'firmware { watchdog #false; }' --flash   # 1
  cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"' --flash    # 2: press Ctrl-C during "writing"
  cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"' --flash --usb-path <port>   # 3
  ```

- **Expected:** 1: `rebooting into the ROM bootloader`, `RP2040 boot device
  appeared on USB <port>` within 2 s, then as 233 step 6 with the new
  build hash, exit 0. 2: the run stops between sectors: `interrupted after
  k of n sectors: a PARTIAL image ... run the flash again with --usb-path
  <port>`, exit 3, the board stays in BOOTSEL (the `RPI-RP2` drive is
  there). 3: as 233 step 6, exit 0. If Ctrl-C came before the first erase:
  `nothing was written`, the old image runs after a replug.
- **Facts this confirms:** the reboot request reaches the ROM USB
  bootloader on the same USB port path (`docs/rp2040.md`); the time it
  takes (the wait is 10 s); a PARTIAL image leaves the ROM reachable
  without BOOT while powered.

**Result 2026-12-02 (hardware session, BTT Eddy USB alone on USB port 7-1.2, main 7c382460, default image, build hash e87deff6430b32ec):** 1 (`--eddy-probe-pullups external`, through the running default image): `rebooting into the ROM bootloader`, `RP2040 boot device appeared on USB 7-1.2 (serial E0C9125B0D9B)`, write and read-back of 408 pages, `came back as eddy`, exit 0; 5.7 s for the whole command including a 3.4 s build. Then the default image the same way (5.9 s), which is what the board runs now. PASSED for the reboot request, the same port path and the come-back. NOT shown: the new build hash, because this image reports the same hash e87deff6430b32ec as the default one (bean ksk-ekpa: the hash folds `external` and `400` as defaults, the RP2040 image's defaults are `internal` and `100`). Steps 2 and 3 (Ctrl-C during the write, recovery by `--usb-path`) not done.

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** a running Eddy USB (build hash `a653911409500263`) re-flashed through its reboot request: boot device on the same USB path (7-1.3), 408 pages in 26 sectors written and read back equal, came back as `eddy` with `fcc9680d7f4dea56`. PASSED.

## 235. Eddy USB by `--uf2-dir` (the fallback) (ksk-gfgx) (needs the user)

- **Energised:** nothing.
- [ ] **Closes:** on hardware, the `--uf2-dir` fallback: `INFO_UF2.TXT`'s
  `Board-ID: RPI-RP2` line (not in the datasheet: recorded from memory of
  the drive, to be confirmed), the mount's block device leading to the USB
  port path in sysfs, the UF2 write and reboot.
- **Do:** BOOT held at plug-in; mount the drive by hand (`udisksctl mount -b
  /dev/sdX1` or `sudo mount`); then

  ```sh
  cat -A <mount>/INFO_UF2.TXT                                # the file as it is, line endings shown
  cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"' --flash --uf2-dir <mount>   # answer y to the identity question
  echo "exit code: $?"; dmesg | tail -30                    # the tool's exit code and the kernel log
  ```

- **Expected:** `INFO_UF2.TXT` has a `Board-ID:` line with `RPI-RP2`; the
  code's expectation of the file is from memory (the datasheet only says the
  file holds "a string description of the UF2 bootloader and version", p.
  142), so the check is tolerant of the case, spacing, line endings and any
  other lines (a version, a model) and strict only about that id. Paste the
  file's whole contents into the report whatever happens (if the line is
  absent the tool refuses with `not an RP2040 boot drive`);
  the tool names the drive's USB port (or says UNVERIFIED and asks), writes
  `kiseki.uf2`, and the board comes back as `eddy` with the build hash,
  exit 0.
- **Record:** the tool's exit code and the kernel log of the write. Once the
  last block is in, the ROM reboots and the drive disappears, so a sync or
  close error right at the end is expected and must NOT make the tool report
  a failed write (it says "every byte of the UF2 file was handed over, then:
  ..." and the come-back check decides); exit 0 when the board comes back as
  `eddy`. Note whether that message appeared. The drive's port is known,
  but the identity is not checked: without `--yes` the question is asked,
  with `--uf2-dir` and `--yes` it is not (the notice still says so).

## 236. First flash of the EBB36 through Katapult over CAN, drivers off (ksk-z91r) (needs the user)

- **Energised:** the EBB36's logic (CAN cable with 24 V, as in normal use);
  no driver enabled, no heater on (the board freshly powered, no daemon or
  `kiseki-cli` session since). The user is present; the board resets (the
  extruder driver releases: nothing falls).
- [ ] **Closes:** flash slice 4 on hardware (simulator and in-memory CAN
  only so far, `crates/kiseki-flash/src/tests_can.rs`): Kiseki discovery
  finds `trident-ebb36`, `uid_hash` read, the bootloader request over the
  node link resets the board into Katapult, the query `[0x00]` on `0x3F0`
  is answered on `0x3F1` by the UUID computed from `uid_hash` (low 6
  bytes, wire order), set node id 128, GET_CANBUS_ID gives that UUID,
  CONNECT (MCU string, application start `0x0800_2000`, block size), the
  blocks over `0x200`/`0x201` with the 200 us gap, read-back, COMPLETE,
  and the come-back by discovery with the build hash just built. Also
  shows Katapult's FDCAN on the G0B1 (test 88) and questions 7 to 10 of
  `docs/katapult-interface.md` "Assumptions not yet confirmed".
- **Equipment:** the Trident's EBB36 CAN V1.2 with Katapult built for CAN
  at 1 Mbit/s (application at `0x0800_2000`), the USB-CAN adapter as `can0`
  up at 1 Mbit/s (`ip link set can0 up type can bitrate 1000000`), an image
  of this change already on the EBB36 (an older image is "another schema"
  and is refused: flash it once by test 237's way), `candump can0` in a
  second terminal (reading only), `configs/printers/trident-octopus-ebb36.kdl`.
- **Do:**

  ```sh
  cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device tool --flash --print   # the plan; touches nothing
  candump -t A can0 > /tmp/can-flash.log &                                                  # record the bus
  cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device tool --flash          # answer y
  kill %1
  ```

- **Expected:** `--print` names `katapult over CAN`, `interface can0`, the
  bus-wide commands (query and set-id, never clear) and exits without any
  frame on the bus (candump idle). The flash prints `tool: \`trident-ebb36\`
  on can0, build hash 0x...`, `about to reset tool (... Katapult UUID
  <12 hex>)`, `entering Katapult`, `Katapult appeared on can0: UUID
  <same>`, `GET_CANBUS_ID confirms the UUID`, the CONNECT line, the
  read-back check line, `written and read back N blocks`, then `flashed
  tool: ... came back as trident-ebb36 on can0`, exit 0. Record: the
  UUID, the CONNECT line, the run's duration, the resend/NACK counts, the
  candump log (frames on `0x3F0`/`0x3F1`/`0x200`/`0x201`; that no `0x3F0`
  frame starts with `0x12`). If no Katapult answers under the computed
  UUID: the message lists the UUIDs seen; record them (test 238 explains
  it) and power-cycle.

## 237. EBB36 already in Katapult, flashed by `--katapult-uuid` (ksk-z91r) (needs the user)

- **Energised:** as 236.
- [ ] **Closes:** on hardware, the explicit path for a board waiting in
  Katapult on CAN and the shared rule for an unchecked identity: without
  `--yes` and without a terminal it is refused with nothing sent; with a
  terminal it asks; with `--katapult-uuid` and `--yes` it does not ask.
- **Do:** power-cycle the EBB36 and double-press its reset within 0.5 s
  (Katapult waits); then

  ```sh
  cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device tool --flash --print   # dry run first: read the plan, nothing is sent
  cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device tool --flash          # with the user present; expect: not found, the waiting UUID listed
  cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device tool --flash \
      --katapult-uuid <the UUID listed> < /dev/null                                         # expect: refused, no terminal
  cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device tool --flash \
      --katapult-uuid <the UUID listed>                                                     # answer y
  ```

- **Expected:** step 1 `no Kiseki device with id \`trident-ebb36\` on can0
  ... Katapult nodes waiting without a node id: <uuid>`, exit 2. Step 2
  `the identity is not checked and there is no terminal to ask ... with
  --katapult-uuid <uuid> --yes`, exit 2, no frame on `0x200`. Step 3 the
  IDENTITY NOT CHECKED notice, the question, then as 236, exit 0.

## 238. `uid_hash` and the Katapult CAN UUID agree on real chips (ksk-z91r)

- **Energised:** logic only (EBB36 as 236; the SKR on USB as 229).
- [ ] **Closes:** user decision 2026-12-02 on real chips: the firmware's
  `kiseki/describe` `uid_hash` is fasthash64 (seed `0xA16231A7`) of the 12
  UID bytes in memory order, and its low 6 bytes, low byte first, are the
  UUID Katapult answers the query with (simulator and the user's test
  vectors only so far); on the SKR, the hash of the UID read through the
  probe equals the board's `uid_hash` (the probe-rs identity check, test
  229, uses the same function).
- **Do:** with the EBB36 running this change's image: `kiseki-cli --can
  can0 --id trident-ebb36 identify` (note `uid_hash` and the printed
  `Katapult CAN UUID`); reach Katapult
  (double reset) and run step 1 of test 237 (the listed UUID); power-cycle.
  On the SKR: run test 229 (its identity line).
- **Expected:** the listed UUID equals the printed `Katapult CAN UUID`,
  the low 6 bytes of `uid_hash`, low byte
  first (`uid_hash` `0x....FCDDEEFF0011` gives `1100ffeeddfc`; write both
  down). If they differ, the UID byte order or the hash
  differs from the user's description: report both values, and use
  `--katapult-uuid` until it is resolved.

## 239. Eddy calibration through the daemon on the Ender 3 (ksk-ffhm) (needs the user)

- **Energised:** X, Y, Z motors (Z jogs blind), no heater.
- [ ] **Closes:** slice 1 of `docs/eddy-calibration-daemon-proposal.md` on
  hardware: the daemon holds the session; a new calibration is in force
  without a restart.
- **Prerequisites:** `configs/printers/ender3-eddy-hwtest.kdl` does not
  load until its PLACEHOLDERs are measured and filled in: run tests 195
  and 190 to 194 first (in their order), which fill in the Z facts (Z
  rotation distance, direction, travel, the probe's offsets and its
  calibration position).
- **Do:** `kiseki-daemon --config configs/printers/ender3-eddy-hwtest.kdl`;
  then `kiseki-cli --daemon enable`, `home x y`, `eddy start`, `eddy jog 1`
  (watch: the nozzle must go UP; if not, `estop`), lower with `eddy jog
  -1`, `-0.1`, `-0.02` onto paper, `eddy accept`, then `kiseki-cli --daemon
  home z` and `reload`. Once, before accept: `eddy reset-jog nozzle-clear`
  only with the nozzle visibly clear (it prints the budget it read and
  resets exactly that).
- **Expected:** every jog moves once; accept writes the file and reports
  RMS; `home z` succeeds at once; `reload` answers unchanged and keeps
  homing.

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** start, jog, accept and `home z` through the daemon as described; the new calibration was in force without a restart (`home z` right after accept). Not done: `reload` answering unchanged after it.

## 240. A duplicate jog over two real WebSocket clients (ksk-ffhm) (needs the user)

- **Energised:** as 239.
- [ ] **Closes:** the stale-jog rule over real sockets: two clients sending
  the same `eddy.jog` (same `session`, `jogs`) move Z once (one answer ok,
  the other `busy` or `stale`).
- **Do:** during an open session of 239, send the same `eddy.jog` request
  (`mm` 0.1) from two WebSocket clients at once (e.g. two `websocat`
  shells), then `eddy status`.
- **Expected:** Z moved 0.1 mm (count up by one).

## 241. `estop` and `machine.abort` mid-sweep on hardware (ksk-ffhm) (needs the user)

- **Energised:** as 239.
- [ ] **Closes:** the sweep ends within one point (under 0.5 s in virtual
  time on the simulator); no file written; Z unhomed; the session closed
  with the reason in the state.
- **Do:** run 239 up to accept; during the sweep `kiseki-cli --daemon
  abort` (once), repeat the procedure and `estop`; time from the command
  to motion stopping (by eye or a log).
- **Expected:** motion stops within about 0.5 s; `eddy status` shows the
  session closed (`eddy.accept failed` / `emergency stop`); no new
  calibration file.

## 242. Release paths end a live session (ksk-ffhm) (needs the user)

- **Energised:** as 239; Z may drop when the motors release.
- [ ] **Closes:** decision 6: `disable` (and `gcode M84`), `reload`,
  `reconnect` during a session run and close it; X/Y moves (`gcode G1 X10`,
  `home x`) are refused.
- **Do:** with a session open, try `gcode G1 X10` and `home x` (refused);
  then each of `disable`, `reload`, `reconnect` with a new session before
  each (support the carriage).
- **Expected:** the refusals move nothing; each release path runs and
  `eddy status` names it as why the session ended.

## 243. Eddy calibration from the web page on the Ender 3 (ksk-z7rn) (needs the user)

- **Energised:** as 239.
- [ ] **Closes:** slice 2 of `docs/eddy-calibration-daemon-proposal.md`
  (the `#/calibration` page) on hardware.
- **Prerequisites:** as 239 (tests 195 and 190 to 194 first); `web/dist`
  built (`cd web && npm ci && npm run build`).
- **Do:** `kiseki-daemon --config configs/printers/ender3-eddy-hwtest.kdl`;
  open `http://127.0.0.1:8780/#/calibration` (or the printer's address
  with `--listen` and `--allow-origin`); Check the probe, Enable motors,
  Home X Y, Start calibration, "Up 1 mm" (watch: the nozzle must go UP;
  answer "Did Z go up on the Up jog?": the Down buttons appear only after
  "Yes"; "No" would end the session without an emergency stop), lower with the Down buttons onto paper, "The paper
  just drags: accept", then Home Z on the result.
- **Expected:** one click moves once (buttons greyed until the answer and
  the reading are in); the budget line counts down; the sweep's progress
  advances; the result shows points, range, RMS, largest residual and the
  file; Home Z succeeds at once.

## 244. Page reload and a second browser during a web calibration (ksk-z7rn) (needs the user)

- **Energised:** as 239.
- [ ] **Closes:** the page takes its step from the daemon's state; nothing
  is sent again after a reconnect.
- **Do:** during an open session of 243 (after a few jogs): reload the
  page; open `#/calibration` on a phone or a second computer; answer the direction question on it and jog once
  from each; then, on one page, stop the daemon's network (or restart the
  browser's connection by suspending the laptop briefly) and bring it
  back; finally `kiseki-cli --daemon disable` with the carriage supported.
- **Expected:** the reloaded page (same tab) shows "Lower to the paper"
  with the same budget and reading and does not ask the direction
  question again; the second computer shows "Did Z go up on the Up jog?"
  with no Down button until it is answered there; a click on the page that has not yet seen the other's jog
  answers "The page was out of date, so nothing moved" and moves nothing;
  after the connection comes back nothing moves until a button is
  pressed; after `disable` both pages return to step 1 with the reason
  (`machine.disable: ...`).

## 245. BTT Eddy USB: board-mode image with the board's probe at 400 kHz / external (ksk-m73k) (needs the user)

- **Energised:** nothing moves; the Eddy USB on its own USB cable, not
  mounted (as 213/217).
- **ksk-xnrj (2026-12-02):** the board's bus is now `i2c-bus "LDC-I2C"`
  (one namespace per board) and the bench config's probe `eddy-probe
  "probe"`; the image hash is now `0xfcc9680d7f4dea56` (same `--print`
  command), so reflash once more before the host connects.
- **ksk-i5di (2026-12-02):** the board file's bus settings moved to
  `i2c-bus "LDC" { speed-khz 400; internal-pull-ups #false }`, which
  changes the board hash again: the bench config's image now reports
  `0x84131b55db600387` (`cargo build-fw
  configs/printers/ender3-eddy-usb-hwtest.kdl --device eddy --print`), and
  the board must be reflashed once with it before the host connects. The
  ksk-ekpa note below is resolved: every bus mode is one image. The
  options `eddy-probe-khz`/`-pullups` no longer appear in `--print`, and
  the copy of the config needs no bus lines removed (it has none now).
- [ ] **Closes:** the board file's probe facts reach a working image:
  `cargo build-fw btt-eddy-usb --board` builds the probe from
  `eddy-probe "LDC"` of `configs/boards/btt-eddy-usb.board.kdl` (400 kHz,
  the RP2040's internal pull-ups off), and a printer config with
  `eddy-probe ... from="eddy:LDC"` and no bus override reads it.
- **Prerequisites:** 217 passed (it did, 2026-12-02). After this branch
  landed, the Eddy USB on the bench still runs the image built before the
  board file had a probe node; the board file is folded into the build
  hash (bench image `0x6292c50c8b8ecf28` before, `0xbc3f0b21d5f5e158`
  after, same options), so the host refuses that board at connect until it
  is reflashed once with the bench config's image. Show the plan first:
  `cargo build-fw configs/printers/ender3-eddy-usb-hwtest.kdl --device eddy
  --flash --print` (hash `0xbc3f0b21d5f5e158`), then the same without
  `--print` (the user or the bench agent only). Note ksk-ekpa: this
  image reports the same build hash as a no-option image (100 kHz /
  internal), so the host's hash check cannot tell them apart here; only
  the device's `Bus` refusal can. Run after ksk-ekpa if the hash must
  prove which image runs.
- **Do:** check the plan first: `cargo build-fw btt-eddy-usb --board
  --config-node 'link "usb" id="eddy"' --flash --print` (config shows
  `eddy-probe "LDC" from="main:LDC" { }`, options `eddy-probe-khz "400"`,
  `eddy-probe-pullups "external"`); then the same without `--print`. Make a
  copy of `configs/printers/ender3-eddy-usb-hwtest.kdl` without the two
  bus lines (`i2c-khz 100`, `i2c-internal-pull-ups #true`) and read the
  probe through it as in 213 (chip ids, 60 s of readings).
- **Expected:** the flash comes back as `eddy`; chip ids 0x5449 0x3055;
  readings as in 213/217 at 400 kHz (typical poll about 0.7 ms), no bus
  error in 60 s. Afterwards re-flash the bench image
  (`cargo build-fw configs/printers/ender3-eddy-usb-hwtest.kdl --device
  eddy --flash`).

## 246. Probe bus clock and pull-ups switched at run time (ksk-i5di) (needs the user)

- **Energised:** nothing moves (probe readings only); the SKR in the Ender 3
  with the coil board on EXP1.8/EXP1.6; separately the Eddy USB on its own
  cable.
- [ ] **Closes:** the device applies `bus_mode` at run time (user decision
  2026-12-02): one image reads the probe at 100 kHz with the MCU's internal
  pull-ups and at 400 kHz with them off, switching on a reconfiguration,
  on the STM32 (`fw/kiseki-fw-stm32/src/i2c_bus.rs`) and the RP2040
  (`fw/kiseki-fw-rp/src/ldc1612.rs`). Tested on the host (mock bus,
  `ldc1612_task_tests.rs`) and the simulator only.
- **Prerequisites:** the images flashed (the user or the bench agent):
  `cargo build-fw configs/printers/ender3-eddy-hwtest.kdl --device main
  --flash` and `cargo build-fw configs/printers/ender3-eddy-usb-hwtest.kdl
  --device eddy --flash` (check each with `--print` first). Both change
  their build hash with this branch (the Eddy USB board file changed; see 245).
  The Eddy USB bench config (`ender3-eddy-usb-hwtest.kdl`) now runs the
  board at 400 kHz with external pull-ups (it ran 100 kHz/internal on
  `main` through its build options); the config summary line shows it.
- **Do (SKR):** with the config as it is (`speed-khz 100; internal-pull-ups
  #true`), `kiseki-cli --config configs/printers/ender3-eddy-hwtest.kdl
  machine "eddy-probe"`: chip ids, 30 s of readings. Then edit the bus to
  `speed-khz 400; internal-pull-ups #false` and run again without
  reflashing; then back to 100/`#true`. With an analyser on SCL, measure
  the clock in each run.
- **Do (Eddy USB):** the bench config as is (board bus, 400 kHz, pull-ups
  off): chip ids and 60 s of readings; then add `i2c-bus "ldc"
  from="eddy:LDC-I2C" { speed-khz 100; internal-pull-ups #true; }` and repeat
  without reflashing; then remove it again.
- **Expected:** every run reads chip ids 0x5449 0x3055 and steady readings,
  no reflash between runs, and the same build hash reported each time.
  SKR coil board without pull-ups: 100 kHz with internal pull-ups works
  (as 195); 400 kHz with pull-ups off is expected to fail with a bus error
  (no pull-ups at all: lines low, `Bus`/`I2c` health in the stats) and must
  recover at 100 kHz on the next run without a power cycle. Eddy USB
  (external pull-ups, #217): both modes read. Analyser: SCL near 100 and
  400 kHz respectively; at 400 kHz/off on the Eddy USB the rise time is the
  external pull-ups' alone. On the SKR coil board with no pull-ups at all
  the boot log may carry one `SdaStuck`/`SclStuck` bus warning: the task
  clears the (floating) bus once before the host's first configuration;
  nothing is read or pushed meanwhile (not a fault).

## 247. Renamed board objects and config names after ksk-xnrj (needs the user)

- **Energised:** nothing moves beyond what the tests that follow it ask.
- [ ] **Closes:** ksk-xnrj (one namespace per board and per config): the
  board hashes of the SKR Mini E3 V3.0 (`0x583d05fa6f9f6104`), the EBB36
  (`0x6ab66634a7f1c94d`) and the Eddy USB changed with the renames
  (`spi-bus "SPI1-BUS"`, `input "ENDSTOP-PB6"`.., `i2c-bus "LDC-I2C"`),
  so every image built before it is refused at connect.
- **Do:** reflash the SKR with `cargo build-fw
  configs/printers/ender3-hwtest.kdl --device main` (Katapult; the
  recovery as in Common setup), then `kiseki-cli --config
  configs/printers/ender3-hwtest.kdl machine status` (or the session the
  next test needs). Repeat for the Eddy USB with the 245 command.
- **Expected:** the host connects and reports the new build hash
  (`cargo build-fw ... --print` shows the expected one); an old image is
  refused at connect with the build-hash message. The steppers now report
  as `stepper-x`, `stepper-y`, `stepper-z` in the summary and logs.

## 248. Z homing from 200 mm on the Ender 3 (ksk-k3gr) (needs the user)

- **Energised:** X, Y, Z; Z moves down about 200 mm in one move.
- [ ] **Closes:** ksk-k3gr (user decision 2026-12-02: homing works from
  any height): the continuous far move, its stop at the range entry
  height, the checked steps after it, and every device kept alive over a
  40 s triggered move (with the Eddy USB the relay keepalive too).
- **Config:** `configs/printers/ender3-eddy-usb-hwtest.kdl` (probe on the
  Eddy USB, no `home-max-approach`, `position-max 250`, homing `speed
  5`, `xy-position 117.5 117.5`: the coil goes to the bed centre for
  Z homing, user decision 2026-12-02), images as in 245/247.
- **Do:** one interactive `machine` session (Z session rule), X/Y homed,
  `home z` (no manual move: the config's `xy-position` puts the coil over
  the bed centre first), then `move Z200` and `home z` (the homed path from 200 mm).
  For the unhomed path the session must forget Z: with the carriage held
  at about 200 mm, end the session and start a new one (the belted Z
  drops on release: hold or support the carriage), X/Y homed,
  `home z` with a hand on the power switch. Three unhomed runs and one homed run.
- **Expected:** one smooth Z motion from 200 mm (no stepping, no pauses)
  down to about 4 mm above the bed, a short stop, then three or four
  short steps and the retract; total about 42 s at 5 mm/s (simulator:
  42.5 s with the probe on the Eddy USB); homed Z within the usual
  tolerance (paper test); no `KeepaliveLost`, no host-loss fault, no
  clock refusal during the long move. Report the time and the homing
  report (stop latency, overshoot).

## 249. Probe unplugged mid continuous move (ksk-k3gr) (needs the user)

- **Energised:** X, Y, Z.
- [ ] **Closes:** ksk-k3gr: the motor device stops Z when the probe
  device is lost during the far move (simulated:
  `probe_device_lost_mid_far_move_stops_the_motor_device`, Z stopped
  0.22 mm after the cut at 5 mm/s).
- **Config:** as 248.
- **Do:** Z unhomed at about 100 mm (as 248), `home z`; while Z is
  moving down above 50 mm, pull the Eddy USB's USB cable. Then, separately
  (a second run, after `recover` and reconnecting), unplug the coil's
  cable at the coil board end during the far move if the coil board has
  a connector (the chip keeps answering? report what it does).
- **Expected:** USB pulled: Z stops within about 50 ms of the cut (the
  mainboard's relay keepalive), the machine faults naming the lost
  device or `KeepaliveLost`; Z stays energised. Coil unplugged: if the
  chip reports errors or stops sampling, the device stops Z
  (`EddyProbeError`/`EddyProbeStale`) and the machine faults; if it keeps
  reading "far", Z is NOT stopped by distance (accepted trade-off): stop
  it by hand before the bed and report it.

## 250. Probe Z homing in place: no X/Y move, coil bounds check (ksk-k3gr) (needs the user)

- **Energised:** X, Y, Z.
- [ ] **Closes:** ksk-k3gr (user decisions 2026-12-02): with no
  `xy-position` `home z` never moves X or Y; it refuses with the coil
  outside the X/Y limits (simulated: `home_z_in_place_never_moves_x_or_y`).
- **Config:** a COPY of `configs/printers/ender3-eddy-usb-hwtest.kdl`
  with its `xy-position 117.5 117.5` line (Z `homing` block) removed
  (the committed file keeps it until pre-home commands exist, bean
  ksk-omuz, user decision 2026-12-02); coil `offset x=-40 y=-10`,
  `calibration-xy 117.5 117.5`. Never commit the copy.
- **Do:** one session. (0) `home` (all axes, as G28): X and Y home,
  then Z is refused at the X/Y home corner. (a) `move X140 Y150`, Z a
  few cm up, `home z`. (b) `move X20 Y150` (coil at X-20, outside), `home z`. (c)
  `move X140 Y150` and `home z` again; then a paper test at that spot and
  at X117.5+40 Y117.5+10 (the calibration spot) after homing there.
- **Expected:** (0) X and Y home, Z refused at once: the coil at
  X-35.00 Y-5.00 outside the limits, "move the toolhead so the coil is
  over the bed first (for example `G1 X157.5 Y127.5`)"; Z does not
  move, the machine stays ready (pinned by the simulator test
  `home_z_in_place_at_the_home_corner_refuses_until_moved`; an automatic
  move will come with bean ksk-omuz). (a) only Z moves (watch X and Y: no motion at all), Z
  homes. (b) refused at once with the coil position X-20.00 and the
  limits, nothing moves, the machine stays ready. (c) homes; the paper
  test agrees at both spots within the bed's flatness (Z 0 follows the
  bed under the coil where it homed).
