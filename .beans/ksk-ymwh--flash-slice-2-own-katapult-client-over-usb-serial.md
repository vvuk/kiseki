---
# ksk-ymwh
title: 'flash slice 2: own Katapult client over USB serial, USB path matching, read-back'
status: completed
type: task
priority: normal
created_at: 2026-12-02T05:27:17Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-qec4
---

docs/firmware-flash-proposal.md section 8. Design accepted by the user 2026-12-01.

## Required unit-test vectors (docs/katapult-interface.md, user-provided 2026-12-01)

- CRC-16/MCRF4XX of ASCII `123456789` = `0x6F91`.
- Wrong-variant tells that must NOT come out: `0x29B1` (CCITT-FALSE), `0x906E` (X.25).
- COMPLETE frame: `01 88 15 00 91 1B 99 03` (CRC of `15 00` = `0x1B91`).
- protocol.md examples: `01 88 f1 00 68 95 99 03`, `01 88 f2 00 00 bf 99 03`.
- Parser: length outside 8..128, bad start/end or CRC -> drop to next `0x01`, no reply; resend on NACK and on timeout.
- NACK rule (user statement 2026-12-01, `docs/katapult-interface.md` "NACK and resynchronisation"): the first bad frame gets one NACK, further bad frames get no reply until a valid frame was received, then the next bad frame is NACKed again; a corrupted length byte makes the bootloader wait for the wrong number of bytes (looks like no reply). The simulated Katapult must behave so, and tests must cover: one NACK then silence; a resend swallowed as the tail of a frame with a too-long length, accepted on a later resend; retry budget sized for it.


## Summary of Changes

Flash slice 2 built (simulator and ptys only, NOT on hardware; hardware tests 231, 232).

- `crates/kiseki-flash/src/katapult/`: `proto.rs` (frames, CRC-16/MCRF4XX, resynchronising `Scanner`, `ConnectInfo`; vectors 0x6F91, not 0x29B1/0x906E, `01 88 15 00 91 1B 99 03`, the protocol.md NACK/error frames), `client.rs` (`Port`, `Client` with resend on NACK/busy/timeout, 8 sends per command, replies matched by command echo and block address; `transfer`: blocks, EOF, read-back of every block, COMPLETE, stop between blocks), `sim.rs` (`SimKatapult` with page-wise erase-on-write and the user's NACK rule; `SimPort` in virtual time with drop/corrupt/long-length/truncate/delay/cut-off faults, busy, wrong read-back).
- `image.rs`: flat binary from the ELF via `kiseki_uf2::load_segments` (shared), must start at the application start and fit the flash.
- `katflow.rs`: the method's flow (bootloader request or 1200-baud touch, Katapult matched on the same USB port path by USB id 1d50:6177, CONNECT checks, write/verify/complete, recovery texts per stage, exit 3 when left in Katapult); a board already in Katapult only by `--port` with Katapult's USB id.
- `usb.rs`: `usb_ttys`, `is_katapult` from sysfs; `env.rs`: `Env` and `Session` extensions, raw serial port with its node lock, interrupt transfer mode.
- Method: Katapult + USB is the default (SKR needs no `--flash-method`); `--print` shows the Katapult plan. `kiseki-fwbuild`: `app_start`, `flash_end` in `FlashFacts`.
- Tests: protocol and client unit tests, the flow in virtual time (`src/tests_katapult.rs`), pty end to end (`tests/katapult_pty.rs`, `tests/katapult_interrupt.rs`, realtime group).
- Docs: proposal section 12, katapult-interface "What the flash client relies on", decisions rows (PROPOSED/impl), user guide 03, fw/README, AGENTS.md, development.md, hardware tests 231, 232.
- Deferred: non-default Katapult USB ids (new bean).

## Fix round (review of flash2, 2026-12-02)

- Unconfirmed reply layouts kept in `katapult/assumed.rs` (one item per open
  question) and exercised before anything is written: REQUEST_BLOCK of the
  first and last block after CONNECT's checks (COMPLETE and nothing written
  if unexpected, the assumption named); SEND_BLOCK's reply checked on the
  first block with a message that says the first page is erased; EOF with
  or without a page count; both recoveries (`--port`, debug probe) in every
  message after Katapult is reached.
- Retry: a late error reply is waited past and answered by one resend;
  acknowledgements carrying an address never sent fail at once as a layout
  error; a 128-byte filler before each resend after a timeout.
- MAX_BLOCK 112 (REQUEST_BLOCK's reply must fit a frame), H723 Katapult end
  checked, malformed `@offset` refused, come-back wait ends on a signal,
  output never panics after a hangup, notice for `--port` on a Katapult
  node, deterministic interrupt test, no leftover process in the held-node
  test, property test of addresses. Docs: katapult-interface.md
  "Assumptions not yet confirmed", proposal section 12, decisions, user
  page, hardware tests 231 and 232.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 231 (ksk-h0d7, todo)
- hwtest 232 (ksk-3r07, todo)
