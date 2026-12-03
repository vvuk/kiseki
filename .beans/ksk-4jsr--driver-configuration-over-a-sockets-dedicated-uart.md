---
# ksk-4jsr
title: Driver configuration over a socket's dedicated UART line (Octopus comm-pin)
status: completed
type: feature
priority: normal
created_at: 2026-11-27T23:57:43Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-ppoi
---

Board files can now describe module sockets with a dedicated single-wire UART line (`driver "socket" { comm-pin "PC4" }`), and the printer config names the module (`driver "tmc2209" sense-ohm=0.11`). What is missing is configuring the module (run-current etc.), refused today by config validation.

Design (PROPOSED):
- Firmware: one half-duplex single-wire UART per socket line. On the Octopus the CS/UART pins (PC4, PD11, PC6, PC7, PF2, PE4, PE1, PD3) are not one USART's pins, so this is a software (bit-banged, timer-paced) UART at e.g. 40 kbaud, or USART half-duplex where the pin has an AF. One line at a time (driver jobs are already serialized in fw-core).
- Board -> firmware table: `DriverInfo { Tmc2209, address 0 }` per socket whose config says tmc2209; but the module kind is a printer-config fact, so the firmware must either be built with the config's module list (build hash covers it) or report `Socket` lines and accept the kind at bring-up (new `kiseki/driver/cfg` request; wire change -> SCHEMA_HASH).
- Address: 0 assumed (TMC2209 MS1/MS2 internal pull-downs with the socket's MS jumpers open) — verify on hardware.
- Host: DriverConfig built from the module's sense-ohm instead of the board's; machine bring-up check unchanged otherwise.
- Config: drop the 'not implemented' error in kiseki-config once the above exists.

Notes from the ksk-ehqh review:
- Bring-up (kiseki-machine machine.rs, driver check): a socket with config `driver` None and device `driver_info` None is accepted today. Once firmware reports a driver for a socket, bring-up errors "the device has a driver register bus the config does not configure"; this bean owns that path.
- `comm-pin` (not `uart-pin`) because the same DRIVERn_CS line is the chip select in SPI mode; add SPI-mode modules here if wanted.
- Config now refuses `hold-fraction`, `driver-mode`, `interpolate`, `run-current`, `max-current` on a socket stepper (pointing here) and warns per socket motor that the current is set by VREF; remove those when this lands.

Hardware tests owed (add to docs/hardware-test-queue.md when built):
- TMC2209 module's PDN_UART is on the socket's CS/MS2 position (J1C pin 8) and answers on address 0 with the MS jumpers open; read IFCNT/GCONF over each of the 8 socket lines.
- Current set over UART matches a measured coil current; VREF-vs-UART precedence.
- DIAG/StallGuard path through the DIAG jumpers (J16..J23).

Note (review of ksk-kv0j): the fw-core configured gate comes from the board-file address table only (`StepOutput::driver`). Sockets with a UART line whose config names a module need a host-supplied "expect driver" (e.g. a driver-attach message that sets the gate in fw-core), not a board-file change.

## Progress (2026-11-28, workspace `sockets`)

Built, all checks green once, not yet reviewed:
- [x] proto `kiseki/driver/attach` (0x16), `DriverError::{BoardDriver, BadAddress}` (schema hash changed, no version bump)
- [x] fw-core: `StepOutput::comm_line`, attach -> bus + gate, `DriverJob::socket`, socket jobs only while motion idle
- [x] fw-support `sw_uart` (software single-wire UART, masked byte timing) + host tests (preemption model, tolerance, errors)
- [x] H723 `socket_bus.rs`, `SOCKET_LINE` tables, lines idle input pull-up
- [x] config: tmc2209 socket modules configured (address= default 0), `plain` kind, refusals kept for unconfigurable sockets
- [x] host/machine attach -> setup -> verify, socket error hints; cli `driver attach`
- [x] sim: comm lines, per-socket module; machine tests/octopus.rs (5 tests)
- [x] ksk-kv0j delta minors (setup_all skip unavailable, emit guard, settle_gpio comment, ever_enabled)
- [x] docs + hardware tests 122-126
- [x] review (one round, fixes applied)
- [ ] hardware tests 122-131

Deferred: ksk-fu66 (SPI modules), ksk-mted (StallGuard/DIAG), ksk-90f8 (other UART kinds).

## Fix round 1 (review REVIEW-sockets.md)

- Socket jobs need a quiet device (`Device::socket_quiet`: no stream running/queued, no stop group slot, no pin toggle scheduled); refusal `MotorActive` (stream) else `Busy`; `Device::take_socket_job` re-checks at take (firmware and sim use it); while a socket job is taken, stream starts, joins, trigger arms and pin toggles get `SocketBusy` (new variant in EnqueueError, GroupError, PinError).
- Host: `read/write_driver_reg` turn `Busy` into an error naming the reason; bring-up socket hint for `Busy`.
- Docs: invariant in tmc2209.md, protocol.md, decisions row; host-loss/VM-cycle note; hardware test 125 made safe, 126 (c) pin check, tests 127-131. Beans ksk-ntys (runtime GSTAT poll), ksk-exc3 (timer-capture receive).

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 116 (ksk-j5rc, todo)
- hwtest 117 (ksk-gkhm, todo)
- hwtest 118 (ksk-eht6, todo)
- hwtest 119 (ksk-dxkz, todo)
- hwtest 120 (ksk-ywgi, todo)
- hwtest 121 (ksk-amrx, todo)
- hwtest 122 (ksk-sh90, todo)
- hwtest 123 (ksk-whao, todo)
- hwtest 124 (ksk-k7n4, todo)
- hwtest 125 (ksk-teka, todo)
- hwtest 126 (ksk-51x1, todo)
- hwtest 127 (ksk-kvbs, todo)
- hwtest 128 (ksk-g9hc, todo)
- hwtest 129 (ksk-m6is, todo)
- hwtest 130 (ksk-1a42, todo)
- hwtest 131 (ksk-dmyl, todo)
