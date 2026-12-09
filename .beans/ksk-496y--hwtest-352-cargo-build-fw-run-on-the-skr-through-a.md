---
# ksk-496y
title: 'hwtest 352: cargo build-fw --run on the SKR through a debug probe'
status: todo
type: task
created_at: 2026-12-09T08:16:08Z
updated_at: 2026-12-09T08:16:08Z
parent: ksk-wfyf
---

Implementation: ksk-kxs9 (slice 3, docs/fw-test-configs-proposal.md 4.5).

Machine config: configs/machines/deadender.kdl (the Ender 3, SKR Mini E3 V3.0, USB), a debug probe on the SKR's SWD header.

What is claimed (built and tested on the host only, with a fake probe-rs and board):
- `cargo build-fw configs/machines/deadender.kdl --device main --run --probe <sel>` runs the flash step's probe-rs pre-flight unchanged (Identify, board state: refused while moving, while a heater is on, while a driver is enabled without --force-release; the chip UID read through the probe and compared with the board's), then `probe-rs download --verify` (the same write as --flash) and `probe-rs run --chip STM32G0B1RE --probe <sel> --non-interactive --preverify <elf>` in the foreground (reads the image back without writing it again; the boot lines of the log appear).
- The defmt log streams in the terminal until Ctrl-C; the tool passes the Ctrl-C on to probe-rs as SIGINT, prints "passed on to `probe-rs run` as SIGINT", probe-rs ends, the tool says "stopped (interrupt): ... runs the new image" and exits 0; the board then runs the new image (`kiseki-device ... identify` shows the config's build hash).
- A Ctrl-C during the write is held until the write ends ("interrupt held until `probe-rs download` ends"); then no `probe-rs run` follows, the board is not reset, exit 1.
- A board-mode image (no device id) runs with `--port <tty>` (state read) or `--dead-board` (state and identity unknown, asked on the terminal); a CAN board (EBB36) runs with `--dead-board`.
- No come-back check is made.

Steps:
- [ ] idle board, one probe: --run writes, the log appears (boot lines), Ctrl-C ends it, identify shows the expected build hash
- [ ] refusals: with the daemon running, --run is refused (the device is owned); with a driver enabled from kiseki-device, refused, then --force-release proceeds after the warning
- [ ] a probe wired to another board (or the wrong --probe): refused by the UID check, nothing written
- [ ] Ctrl-C during the write (press it within the first second): held, the write finishes, no `probe-rs run`, exit 1; then Ctrl-C during the log: the messages above, exit 0, and whether probe-rs leaves the core running (identify answers) or halted
- [ ] board mode: `cargo build-fw btt-skr-mini-e3-v3.0 --board --run --port <tty>` (state read, identity checked) and `... --run --dead-board` (asks; the log appears)
- [ ] optional, on the Trident: the EBB36 under the probe, `cargo build-fw btt-ebb36-v1.2 --board --config-node 'firmware { status-pin "<free pin>" }' --run --dead-board` (status LED on SWDIO otherwise), log appears
- [ ] the H750 refusal is a plan-time refusal (no hardware needed; covered by tests)

Record: the commands, the first lines of the log, the identify output.
