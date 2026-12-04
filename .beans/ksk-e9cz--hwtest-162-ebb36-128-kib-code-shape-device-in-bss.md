---
# ksk-e9cz
title: "hwtest 162: EBB36 128 KiB code shape: device in .bss, locked-out build (ksk-184d)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-r7oy
---

Hardware test 162 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 162" or "#162" mean this bean).

Implementation: ksk-184d

- [ ] **Closes:** ksk-184d (the `small_flash` shape: `DEVICE` holds a
  reference to a zero-initialised `StaticCell`; nothing else exercises it).
- **Equipment:** as #160; CAN adapter `can0`, `DEVICE` = `kiseki-device` built
  on Linux (SocketCAN built in).
- **Build:** two images: (a) `cargo build-fw btt-ebb36-v1.2 --board
  --config-node 'firmware { status-pin "PB9" }'`; (b) the same with
  `--config-node 'firmware { status-pin "PB9"; watchdog #true }' --features boot-crystal-test`
  (the fake-failure build, as #157).
- **Do:** with (a): boot, `$DEVICE devices --can can0 --reset`, `$DEVICE --can
  can0 --id <ID> identify`, `$DEVICE --can can0 --id <ID> clock`, then 30 s
  idle and read the 10 s `motion tick cost` / `tick split` lines over SWD.
  Repeat identify and clock with (b), 10 s after power-up.
- **Expected:** (a) boots without a hard fault (the motion tick runs from
  the first SysTick with the device in .bss), identify answers with board
  `btt-ebb36-v1.2`, clock offset/rate settle, tick cost lines as #160.
  (b) log has `boot check failed: boot-crystal-test ...` and `BootCheck
  latched`, the board is reachable (identify answers) and locked out, no
  watchdog reset loop.
