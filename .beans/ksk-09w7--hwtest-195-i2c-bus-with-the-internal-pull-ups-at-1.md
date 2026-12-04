---
# ksk-09w7
title: 'hwtest 195: I2C bus with the internal pull-ups at 100 kHz, drivers off (needs the user)'
status: scrapped
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-04T01:46:56Z
parent: ksk-jnvq
---

Hardware test 195 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 195" or "#195" mean this bean).

Implementation: ksk-i5di, ksk-qp36 (named in the queue section "Eddy-current Z probe: LDC1612 (90-105, 190-195)"; the test itself names no bean)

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
> **Since ksk-yr89 the firmware reports it:** `kiseki-cli eddy status` prints
> (and `eddy.status` carries as `polls`; the window starts at the previous
> `eddy status`, so run it twice and read the second)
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
  the bring-up of `kiseki-printer --config configs/printers/ender3-eddy-hwtest.kdl`
  (the daemon, left running; configuration and sampling; never enables)
  and `kiseki-cli eddy status` from a second terminal, and then 10 minutes
  of sampling with the probe configured, the daemon still running
  (`defmt` log on RTT or the daemon log, `kiseki-cli log`). Stop the
  daemon with Ctrl-C at the end.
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
    the device's report (the poll-timing line of `kiseki-cli eddy status`
    above), they feed
    `docs/eddy-probe.md` "Latency budget and overshoot" (about 12 ms stop
    latency at the slow end);
  - no `Bus` failure, no `SdaStuck`/`SclStuck` and no bus-recovery line
    in the defmt log over the 10 minutes.
  - **The rise time itself (30 to 70 %), the 0.7 VDD level and the data
    set-up are NOT judged by the analyser.** They need an oscilloscope:
    optional extra step, SCL and SDA idle-high and during `kiseki-cli eddy status`:
    expect about 1.7 µs (0.6 to 4.7 µs), above the 1 µs the I2C
    specification allows at 100 kHz (record it); SDA settled before each
    SCL rise; SCL high above 2.31 V. Without a scope the decoded ACKs, the
    SCL period and the error-free run are the evidence.
  If frames fail, NACK or the SCL period is above 20 µs: report it, do not
  continue to 90 (the options then are a shorter cable or another wiring:
  user decision).

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.

## Reasons for Scrapping

The EXP1 bare-coil probe wiring and its config `ender3-eddy-hwtest.kdl` are gone (user decision 2026-12-03, ksk-67cr): the printer probes with the BTT Eddy USB (`configs/printers/ender3-skr-mini-eddy.kdl`). This test only makes sense for the coil on EXP1.8/EXP1.6.
