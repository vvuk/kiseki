---
# ksk-e2i4
title: "hwtest 220: Config reload with the SKR attached (ksk-2j7t) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-esyi
---

Hardware test 220 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 220" or "#220" mean this bean).

Implementation: ksk-2j7t

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- **Energised:** X and Y drivers enabled and homed before the reload
  (the reload releases them). No heater, no Z, no E.

- [ ] **Closes:** `config.reload` and SIGHUP against a real device: an
  unchanged file does nothing, a broken file leaves the running session
  untouched, a changed file ends the session (every device halted,
  motors released) and brings the board up again with the new config;
  a reload after an `estop` comes up halted and latched.
- **Equipment:** as #197 (`$C` is `kiseki-cli`); a copy of
  `configs/printers/ender3-skr-mini-eddy.kdl` the daemon was started with, to edit.
- **Do:**

  ```sh
  $C enable; $C home x y
  $C reload                    # (a) unchanged
  # (b) break the copy (a misspelt node name), then:
  $C reload; echo $?           # errors printed, exit 1; status still idle, homed
  # (c) restore it and change faulted-release-timeout, then:
  kill -HUP $(pidof kiseki-printer); sleep 3; $C log | tail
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
