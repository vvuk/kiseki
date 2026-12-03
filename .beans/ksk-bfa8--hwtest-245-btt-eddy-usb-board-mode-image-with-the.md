---
# ksk-bfa8
title: "hwtest 245: BTT Eddy USB: board-mode image with the board's probe at 400 kHz / external (ksk-m73k) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 245 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 245" or "#245" mean this bean).

Implementation: ksk-m73k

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
