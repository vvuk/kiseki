---
# ksk-cfzv
title: 'hwtest 262: Fans, heater-linked fan force-on and an led after the generic PWM output rename (ksk-m0d6)'
status: todo
type: task
created_at: 2026-12-05T03:21:05Z
updated_at: 2026-12-05T03:21:05Z
parent: ksk-4z4l
blocked_by:
    - ksk-9ars
---

Closes: the generic PWM output rename (board `pwm-output`, wire `kiseki/pwm/cfg` and `kiseki/pwm/set`, new `SCHEMA_HASH` and board hashes) changes no behaviour on hardware: fans, the device-side heater-linked fan force-on and an `led` on a PWM output still work after a reflash (simulator only so far).

Equipment: the Ender 3 with the SKR Mini E3 V3.0 and the BTT Eddy USB, a multimeter or an eye on the fans, an LED (or a meter) on a free fan connector, a hand on the power switch.

Setup: build and flash both devices from `configs/printers/ender3-skr-mini-eddy.kdl` (`cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main --flash`, then `--device eddy --flash`). Add for this test `led "test" output="main:FAN1" { default 0 }` on the free FAN1 output with an LED or a meter on it (remove it afterwards).

Do:
1. `kiseki-device --serial $DEV identify` on each device: the new schema hash is accepted and the build hash matches what `cargo build-fw ... --print` shows. The old images (before ksk-m0d6) are refused by the new host with a schema or build-hash mismatch.
2. Start the daemon on the config: bring-up passes on both devices.
3. `SET_FAN FAN=fan2 SPEED=0.5`, then `SPEED=1`, then `SPEED=0` (fan2 on FAN2, manual): the fan runs at about half, full, then stops.
4. `SET_HEATER_TEMPERATURE HEATER=hotend TARGET=60`: fan0 on FAN0 (heater-linked, `on-above 50`) comes on when the hotend passes 50 °C; stop the daemon (host loss) while hot: the fan stays on, forced by the device, until the hotend has cooled below the threshold.
5. `SET_LED LED=test BRIGHTNESS=0.5`, then `1`, then `0`: the LED (or the meter on its output) follows.
6. `kiseki-device --serial $DEV pwm 2 50% --hold 5` without the daemon: FAN2 (PWM output 2) runs at half for 5 s.

Expected: every step as before the rename; no machine or device fault; no change in duty or frequency.

Implementation: ksk-m0d6
