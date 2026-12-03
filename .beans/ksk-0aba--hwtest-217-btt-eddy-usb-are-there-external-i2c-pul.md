---
# ksk-0aba
title: "hwtest 217: BTT Eddy USB: are there external I2C pull-ups? (first bus test)"
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-mchu
---

Hardware test 217 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 217" or "#217" mean this bean).

Implementation: none named by a bean id (see "Closes" below)
Related beans named in the text: ksk-m73k, ksk-yr89, ksk-ekpa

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

## Summary of Changes

Run on hardware; the results are recorded above (migrated from the queue file 2026-12-02). Parts the results say were not done are noted there.
