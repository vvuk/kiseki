---
# ksk-5ocr
title: 'Hardware session: Eddy USB mounted on the Ender 3, Z homing through the relay (SKR + Eddy USB)'
status: in-progress
type: task
priority: normal
created_at: 2026-12-03T03:49:55Z
updated_at: 2026-12-03T04:37:41Z
---

Hardware session 2026-12-02 (third part): SKR Mini E3 V3.0 in the Ender 3 as main, BTT Eddy USB mounted on the toolhead on its own USB cable (offset x=-40 y=-10, user-stated). Z: rotation distance 40 with an 80:16 gear = 8 mm per motor revolution (user-stated). Driven through kiseki-daemon by the coordinator; the user watches.

- [ ] Config for the mounted probe with Z homing (ender3-eddy-usb-hwtest.kdl), runs on --sim
- [ ] Flash Eddy USB (rp2040-rom, test 234) and SKR (Katapult USB, test 231)
- [ ] Two-device bring-up through the daemon (214, 196), probe ids and readings (213, 245)
- [ ] Z direction and distance (191), readings vs height (190/94)
- [ ] Calibration through the daemon (193, 96, 239)
- [ ] Z homing through the relay (216), repeatability (97), latency numbers (215, ksk-ggwt)
- [ ] Results into docs/hardware-test-queue.md

## Results so far (2026-12-02)

- Eddy USB flashed through the ROM bootloader by 'cargo build-fw --flash' (test 234): came back as eddy with fcc9680d7f4dea56.
- SKR flashed through Katapult over USB (test 231): first run failed after entering Katapult with '/dev/ttyACM1: Permission denied' (the node was accessible a moment later: opened before udev applied the access rule, as ksk-18st for the RP2040); second run with --port /dev/ttyACM1 --yes flashed it, f93ed334fd2d9727. That run printed no result line after the identity warning (to check).
- Daemon on both real devices (196, 214): connected, real-time priority refused. Probe ids 0x5449 0x3055, 3135.0 kHz +-9..14 Hz with the bed out of range (as free air on the bench).
- Enable, home x y through the daemon (197). Config reload with a changed config (220): session ended, devices up again.
- Z direction (191): with invert-direction #true the +1 mm jog went DOWN; now #false. Rotation distance 8 not measured with a ruler (user: scale is fine).
- Getting to the bed (193): about 74 mm of descent, three budget resets: ksk-nbu7.
- Calibration through the daemon (96, 239): 51 points 0..5 mm, 3141486..3165233 Hz, fit RMS 0.0025 mm (largest 0.0060 mm). Free air 3135.0 kHz is 6.5 kHz below f_lo, inside one span (23.7 kHz) (194a first half).
- Z homing through the relay (216) at 3 mm/s: 7 of 9 homed, about 2.9 to 3.1 s from Z 4; the probe at Z 4.000 after the retract read 3.9440..3.9484 mm over 6 runs (4 um spread; constant 0.055 mm below the commanded 4, not explained). 2 of 9 faulted on the eddy clock model: bug bean filed. The daemon prints no stop latency or overshoot for a homing (215 numbers not available through it).

## Results after the ksk-94fx fix (2026-12-02)

- Limit 350 us per device, refusal instead of fault: 15 homings, no clock refusal, then homing 16 FAULTED with 'eddy probe approach ended badly: StopUnconfirmed([0])' (cause not determined; the message then carried no detail).
- With the at-rest case and the detailed message built in: 40 of 40 homings at 3 mm/s, 2.6 to 2.9 s each (the first 9.9 s: lift from the trigger height first). No fault, so the new message has not been seen on hardware.
- Probe reading at Z 4 after each homing drifted down over the 40 runs, 3.9372 -> about 3.920 mm (17 um in about 2 min; run-to-run scatter about +-3 um). Not explained (coil warming with no temperature compensation is one candidate).

- 5 mm/s series (config speed 5, reload): 20 of 20 homed, 2.1 to 2.3 s each, probe reading at Z 4 afterwards 3.917 to 3.924 mm (same band as the last 3 mm/s runs); no fault, no refusal. No latency or overshoot figures (the daemon prints none).

- Eddy USB unplugged mid-approach (tests 33, 101 in spirit; home z from Z 25 at 5 mm/s, cable pulled during the stepped descent): machine faulted 'homing z: device fault KeepaliveLost on Group(1) during the eddy probe approach (motion stopped)'; status: main connected, eddy 'link lost (BrokenPipe); reconnect once it is back'; user: 'worked great'. After replug: reconnect brought both devices up and latched on the fault main still held (KeepaliveLost, Group(1), detail 70; cleared), as designed; recover, enable, home x y worked; probe reads again (3134983 Hz, above range). Stop distance and latency not measured.
