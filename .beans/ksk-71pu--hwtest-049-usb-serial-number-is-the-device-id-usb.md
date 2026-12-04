---
# ksk-71pu
title: "hwtest 049: USB serial number is the device id; USB by id; stable identify"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-aj08
blocked_by:
    - ksk-hrmo
---

Hardware test 49 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 49" or "#49" mean this bean).

Implementation: ksk-v79r

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini-test-fixture.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** ksk-v79r (hardware check, USB part).
- **Needs:** test 1 (flashing). Firmware from this change.
- **Do:**

  ```sh
  ls -l /dev/serial/by-id/
  $DEVICE devices                 # by name, opens nothing
  $DEVICE devices --usb-details   # opens each port: no host running
  $DEVICE --serial /dev/serial/by-id/usb-Kiseki_Kiseki_device_*-if00 identify
  # rebuild with an override and flash it:
  cargo build-fw btt-skr-mini-e3-v3.0 --board --config-node 'link "usb" id="bench-main"'
  cargo build-fw btt-skr-mini-e3-v3.0 --board --config-node 'link "usb" id="Bad_Id"'   # must fail
  ls -l /dev/serial/by-id/
  # printer config with `link "usb" id="bench-main"` instead of path=:
  kiseki-printer --config configs/printers/ender3-skr-mini-test-fixture.kdl exec M114   # one-shot: bring-up once, exit 0 (3 with the error)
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
  in the config bring-up says (`bring-up failed: ...`, exit 3) `no Kiseki USB device with id ...` and lists
  the ids found. Flash firmware with an older schema (a build from before
  this change will not do: it has no stable identify; use a later
  schema-changing build) and check `devices --usb-details` says
  `INCOMPATIBLE ... reflash`.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
